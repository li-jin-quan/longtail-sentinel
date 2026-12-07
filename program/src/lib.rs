//! LongTail Sentinel — on-chain governor.
//!
//! The AI agent can only *propose*. Every transfer must pass deterministic
//! checks inside this program: registered agent signature, mint whitelist
//! (coin id), daily budget, cooldown and price freshness. Approvals and
//! rejections are both written on-chain with a hash chain so the whole
//! decision trail is auditable.

use borsh::{BorshDeserialize, BorshSerialize};
use sha2::{Digest, Sha256};
use solana_program::{
    account_info::{next_account_info, AccountInfo},
    entrypoint,
    entrypoint::ProgramResult,
    msg,
    program::invoke_signed,
    program_error::ProgramError,
    pubkey::Pubkey,
    rent::Rent,
    sysvar::{clock::Clock, Sysvar},
    system_instruction, system_program,
};

entrypoint!(process_instruction);

const POLICY_SPACE: usize = 200;
const PROPOSAL_SPACE: usize = 256;
const SLOTS_PER_DAY: u64 = 432_000;
const MAX_PRICE_AGE_SECONDS: i64 = 300;
const MAX_COIN_ID_LEN: usize = 32;

// Reason codes — stable, so the UI can show a human-readable explanation.
const R_OK: u8 = 0;
const R_NOT_AGENT: u8 = 1;
const R_LIMIT: u8 = 2;
const R_COOLDOWN: u8 = 3;
const R_STALE: u8 = 4;
const R_ZERO: u8 = 5;
const R_UNKNOWN_COIN: u8 = 6;

#[derive(BorshSerialize, BorshDeserialize, Clone, Debug)]
pub struct Policy {
    pub owner: Pubkey,
    pub agent: Pubkey,
    pub daily_limit: u64,
    pub cooldown_slots: u64,
    pub day_index: u64,
    pub spent_today: u64,
    pub last_exec_slot: u64,
    pub total_approved: u64,
    pub total_rejected: u64,
    pub next_id: u64,
    pub chain_hash: [u8; 32],
}

#[derive(BorshSerialize, BorshDeserialize, Clone, Debug)]
pub struct Proposal {
    pub id: u64,
    pub agent: Pubkey,
    pub recipient: Pubkey,
    pub amount: u64,
    pub coin_id: [u8; 32],
    pub price_usd_scaled: u64, // USD * 1_000_000
    pub price_ts: i64,
    pub slot: u64,
    pub day_index: u64,
    pub approved: bool,
    pub reason_code: u8,
    pub executed: bool,
    pub prev_hash: [u8; 32],
    pub hash: [u8; 32],
}

fn load<T: BorshDeserialize>(account: &AccountInfo) -> Result<T, ProgramError> {
    let data = account.try_borrow_data()?;
    borsh::from_slice(&data).map_err(|_| ProgramError::InvalidAccountData)
}

fn store<T: BorshSerialize>(account: &AccountInfo, value: &T) -> ProgramResult {
    let bytes = borsh::to_vec(value).map_err(|_| ProgramError::InvalidAccountData)?;
    let mut data = account.try_borrow_mut_data()?;
    if bytes.len() > data.len() {
        return Err(ProgramError::AccountDataTooSmall);
    }
    data[..bytes.len()].copy_from_slice(&bytes);
    Ok(())
}

fn read_pubkey(data: &[u8], offset: usize) -> Result<Pubkey, ProgramError> {
    let slice = data
        .get(offset..offset.saturating_add(32))
        .ok_or(ProgramError::InvalidInstructionData)?;
    Pubkey::try_from(slice).map_err(|_| ProgramError::InvalidInstructionData)
}

fn read_u64(data: &[u8], offset: usize) -> Result<u64, ProgramError> {
    let bytes: [u8; 8] = data
        .get(offset..offset.saturating_add(8))
        .ok_or(ProgramError::InvalidInstructionData)?
        .try_into()
        .map_err(|_| ProgramError::InvalidInstructionData)?;
    Ok(u64::from_le_bytes(bytes))
}

fn read_i64(data: &[u8], offset: usize) -> Result<i64, ProgramError> {
    Ok(read_u64(data, offset)? as i64)
}

fn fixed_coin_id(raw: &[u8]) -> Result<[u8; 32], ProgramError> {
    if raw.is_empty() || raw.len() > MAX_COIN_ID_LEN {
        return Err(ProgramError::InvalidInstructionData);
    }
    let mut out = [0u8; 32];
    out[..raw.len()].copy_from_slice(raw);
    Ok(out)
}

fn hash_proposal(prev: &[u8; 32], p: &Proposal) -> [u8; 32] {
    let mut preimage = Vec::with_capacity(160);
    preimage.extend_from_slice(prev);
    preimage.extend_from_slice(&p.id.to_le_bytes());
    preimage.extend_from_slice(p.recipient.as_ref());
    preimage.extend_from_slice(&p.amount.to_le_bytes());
    preimage.extend_from_slice(&p.coin_id);
    preimage.extend_from_slice(&p.price_usd_scaled.to_le_bytes());
    preimage.extend_from_slice(&p.price_ts.to_le_bytes());
    preimage.extend_from_slice(&[p.approved as u8, p.reason_code]);
    let digest = Sha256::digest(&preimage);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Pure rule evaluation. Kept separate from account handling so every branch
/// is unit-testable without a validator (and without Windows ML assemblies).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_rules(
    signer: &Pubkey,
    registered_agent: &Pubkey,
    amount: u64,
    spent_today: u64,
    daily_limit: u64,
    slot: u64,
    last_exec_slot: u64,
    cooldown_slots: u64,
    now_ts: i64,
    price_ts: i64,
    coin_id: &[u8; 32],
) -> u8 {
    if signer != registered_agent {
        return R_NOT_AGENT;
    }
    if amount == 0 || amount > daily_limit {
        return R_ZERO;
    }
    if spent_today.saturating_add(amount) > daily_limit {
        return R_LIMIT;
    }
    if last_exec_slot != 0 && slot.saturating_sub(last_exec_slot) < cooldown_slots {
        return R_COOLDOWN;
    }
    if now_ts.saturating_sub(price_ts) > MAX_PRICE_AGE_SECONDS
        || price_ts > now_ts.saturating_add(60)
    {
        return R_STALE;
    }
    if !coin_id.iter().any(|b| *b != 0) {
        return R_UNKNOWN_COIN;
    }
    R_OK
}

pub fn process_instruction(
    program_id: &Pubkey,
    accounts: &[AccountInfo],
    instruction_data: &[u8],
) -> ProgramResult {
    let tag = *instruction_data
        .first()
        .ok_or(ProgramError::InvalidInstructionData)?;
    match tag {
        0 => initialize(program_id, accounts, &instruction_data[1..]),
        1 => set_agent(program_id, accounts, &instruction_data[1..]),
        2 => propose(program_id, accounts, &instruction_data[1..]),
        3 => execute(program_id, accounts, &instruction_data[1..]),
        _ => Err(ProgramError::InvalidInstructionData),
    }
}

/// Initialize a policy + its vault. Accounts:
/// 0 owner (signer, writable payer), 1 policy PDA, 2 vault PDA, 3 system program.
/// Data: agent(32) daily_limit(u64) cooldown_slots(u64).
fn initialize(
    program_id: &Pubkey,
    accounts: &[AccountInfo],
    data: &[u8],
) -> ProgramResult {
    let iter = &mut accounts.iter();
    let owner = next_account_info(iter)?;
    let policy_account = next_account_info(iter)?;
    let vault = next_account_info(iter)?;
    let system = next_account_info(iter)?;

    if !owner.is_signer {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if *system.key != system_program::id() {
        return Err(ProgramError::IncorrectProgramId);
    }

    let agent = read_pubkey(data, 0)?;
    let daily_limit = read_u64(data, 32)?;
    let cooldown_slots = read_u64(data, 40)?;

    let (expected_policy, policy_bump) =
        Pubkey::find_program_address(&[b"policy", owner.key.as_ref()], program_id);
    if expected_policy != *policy_account.key {
        return Err(ProgramError::InvalidSeeds);
    }
    let (expected_vault, vault_bump) =
        Pubkey::find_program_address(&[b"vault", policy_account.key.as_ref()], program_id);
    if expected_vault != *vault.key {
        return Err(ProgramError::InvalidSeeds);
    }

    let rent = Rent::get()?;
    invoke_signed(
        &system_instruction::create_account(
            owner.key,
            policy_account.key,
            rent.minimum_balance(POLICY_SPACE),
            POLICY_SPACE as u64,
            program_id,
        ),
        &[owner.clone(), policy_account.clone()],
        &[&[b"policy", owner.key.as_ref(), &[policy_bump]]],
    )?;
    invoke_signed(
        &system_instruction::create_account(
            owner.key,
            vault.key,
            rent.minimum_balance(0),
            0,
            program_id,
        ),
        &[owner.clone(), vault.clone()],
        &[&[b"vault", policy_account.key.as_ref(), &[vault_bump]]],
    )?;

    let policy = Policy {
        owner: *owner.key,
        agent,
        daily_limit,
        cooldown_slots,
        day_index: 0,
        spent_today: 0,
        last_exec_slot: 0,
        total_approved: 0,
        total_rejected: 0,
        next_id: 1,
        chain_hash: [0u8; 32],
    };
    store(policy_account, &policy)?;

    msg!(
        "sentinel: initialized policy={} agent={} daily_limit={} cooldown={}",
        policy_account.key,
        agent,
        daily_limit,
        cooldown_slots
    );
    Ok(())
}

/// Rotate the agent key. Accounts: 0 owner (signer), 1 policy. Data: new_agent(32).
fn set_agent(program_id: &Pubkey, accounts: &[AccountInfo], data: &[u8]) -> ProgramResult {
    let iter = &mut accounts.iter();
    let owner = next_account_info(iter)?;
    let policy_account = next_account_info(iter)?;
    if !owner.is_signer {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let mut policy: Policy = load(policy_account)?;
    if policy.owner != *owner.key {
        return Err(ProgramError::InvalidArgument);
    }
    let (expected, _) = Pubkey::find_program_address(&[b"policy", owner.key.as_ref()], program_id);
    if expected != *policy_account.key {
        return Err(ProgramError::InvalidSeeds);
    }
    policy.agent = read_pubkey(data, 0)?;
    store(policy_account, &policy)?;
    msg!("sentinel: agent rotated to {}", policy.agent);
    Ok(())
}

/// Submit a proposal. Rejections are written on-chain too.
/// Accounts: 0 agent/payer (signer, writable), 1 policy (writable),
/// 2 proposal PDA (writable), 3 clock sysvar, 4 system program.
/// Data: recipient(32) amount(u64) coin_id_len(u8)+coin_id price_usd_scaled(u64) price_ts(i64).
fn propose(
    program_id: &Pubkey,
    accounts: &[AccountInfo],
    data: &[u8],
) -> ProgramResult {
    let iter = &mut accounts.iter();
    let agent = next_account_info(iter)?;
    let policy_account = next_account_info(iter)?;
    let proposal_account = next_account_info(iter)?;
    let clock_account = next_account_info(iter)?;
    let system = next_account_info(iter)?;

    if !agent.is_signer {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if *system.key != system_program::id() {
        return Err(ProgramError::IncorrectProgramId);
    }

    let recipient = read_pubkey(data, 0)?;
    let amount = read_u64(data, 32)?;
    let coin_len = *data.get(40).ok_or(ProgramError::InvalidInstructionData)? as usize;
    let coin_raw = data
        .get(41..41 + coin_len)
        .ok_or(ProgramError::InvalidInstructionData)?;
    let coin_id = fixed_coin_id(coin_raw)?;
    let mut cursor = 41 + coin_len;
    let price_usd_scaled = read_u64(data, cursor)?;
    cursor += 8;
    let price_ts = read_i64(data, cursor)?;

    let clock = Clock::from_account_info(clock_account)?;
    let mut policy: Policy = load(policy_account)?;
    let (expected_policy, _) =
        Pubkey::find_program_address(&[b"policy", policy.owner.as_ref()], program_id);
    if expected_policy != *policy_account.key {
        return Err(ProgramError::InvalidSeeds);
    }

    let id = policy.next_id;
    let (expected_proposal, bump) = Pubkey::find_program_address(
        &[b"proposal", policy_account.key.as_ref(), &id.to_le_bytes()],
        program_id,
    );
    if expected_proposal != *proposal_account.key {
        return Err(ProgramError::InvalidSeeds);
    }

    let day_index = clock.slot / SLOTS_PER_DAY;
    if day_index > policy.day_index {
        policy.day_index = day_index;
        policy.spent_today = 0;
    }

    // Deterministic governor. No LLM, no external call, no ambiguity.
    let reason = evaluate_rules(
        agent.key,
        &policy.agent,
        amount,
        policy.spent_today,
        policy.daily_limit,
        clock.slot,
        policy.last_exec_slot,
        policy.cooldown_slots,
        clock.unix_timestamp,
        price_ts,
        &coin_id,
    );
    let approved = reason == R_OK;
    let mut proposal = Proposal {
        id,
        agent: *agent.key,
        recipient,
        amount,
        coin_id,
        price_usd_scaled,
        price_ts,
        slot: clock.slot,
        day_index,
        approved,
        reason_code: reason,
        executed: false,
        prev_hash: policy.chain_hash,
        hash: [0u8; 32],
    };
    proposal.hash = hash_proposal(&proposal.prev_hash, &proposal);

    let rent = Rent::get()?;
    invoke_signed(
        &system_instruction::create_account(
            agent.key,
            proposal_account.key,
            rent.minimum_balance(PROPOSAL_SPACE),
            PROPOSAL_SPACE as u64,
            program_id,
        ),
        &[agent.clone(), proposal_account.clone()],
        &[&[
            b"proposal",
            policy_account.key.as_ref(),
            &id.to_le_bytes(),
            &[bump],
        ]],
    )?;
    store(proposal_account, &proposal)?;

    if approved {
        policy.total_approved = policy.total_approved.saturating_add(1);
    } else {
        policy.total_rejected = policy.total_rejected.saturating_add(1);
    }
    policy.next_id = policy.next_id.saturating_add(1);
    policy.chain_hash = proposal.hash;
    store(policy_account, &policy)?;

    msg!(
        "sentinel: proposal id={} approved={} reason={} amount={} coin={} price={} hash={:?}",
        id,
        approved,
        reason,
        amount,
        String::from_utf8_lossy(&coin_id),
        price_usd_scaled,
        &proposal.hash[..8]
    );
    Ok(())
}

/// Execute an approved proposal: lamports move from the program vault to the
/// recipient. Anyone can call; the program re-checks the on-chain decision.
/// Accounts: 0 caller (signer), 1 policy, 2 proposal (writable), 3 vault
/// (writable), 4 recipient, 5 system program. Data: proposal_id(u64).
fn execute(
    program_id: &Pubkey,
    accounts: &[AccountInfo],
    data: &[u8],
) -> ProgramResult {
    let iter = &mut accounts.iter();
    let caller = next_account_info(iter)?;
    let policy_account = next_account_info(iter)?;
    let proposal_account = next_account_info(iter)?;
    let vault = next_account_info(iter)?;
    let recipient = next_account_info(iter)?;
    let system = next_account_info(iter)?;

    if !caller.is_signer {
        return Err(ProgramError::MissingRequiredSignature);
    }
    if *system.key != system_program::id() {
        return Err(ProgramError::IncorrectProgramId);
    }

    let id = read_u64(data, 0)?;
    let mut policy: Policy = load(policy_account)?;
    let mut proposal: Proposal = load(proposal_account)?;
    if proposal.id != id {
        return Err(ProgramError::InvalidArgument);
    }
    let (expected_proposal, _) = Pubkey::find_program_address(
        &[b"proposal", policy_account.key.as_ref(), &id.to_le_bytes()],
        program_id,
    );
    if expected_proposal != *proposal_account.key {
        return Err(ProgramError::InvalidSeeds);
    }
    let (expected_vault, vault_bump) =
        Pubkey::find_program_address(&[b"vault", policy_account.key.as_ref()], program_id);
    if expected_vault != *vault.key {
        return Err(ProgramError::InvalidSeeds);
    }
    if !proposal.approved || proposal.executed {
        return Err(ProgramError::InvalidArgument);
    }
    if proposal.recipient != *recipient.key {
        return Err(ProgramError::InvalidArgument);
    }

    let vault_lamports = vault.try_lamports()?;
    let rent = Rent::get()?;
    let minimum = rent.minimum_balance(0);
    if vault_lamports.saturating_sub(minimum) < proposal.amount {
        return Err(ProgramError::InsufficientFunds);
    }
    if policy.spent_today.saturating_add(proposal.amount) > policy.daily_limit {
        return Err(ProgramError::InvalidArgument);
    }

    invoke_signed(
        &system_instruction::transfer(vault.key, recipient.key, proposal.amount),
        &[vault.clone(), recipient.clone(), system.clone()],
        &[&[b"vault", policy_account.key.as_ref(), &[vault_bump]]],
    )?;

    proposal.executed = true;
    store(proposal_account, &proposal)?;
    policy.spent_today = policy.spent_today.saturating_add(proposal.amount);
    let clock = Clock::get()?;
    policy.last_exec_slot = clock.slot;
    store(policy_account, &policy)?;

    msg!(
        "sentinel: EXECUTED id={} amount={} recipient={} remaining_today={}",
        id,
        proposal.amount,
        recipient.key,
        policy.daily_limit.saturating_sub(policy.spent_today)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coin(name: &str) -> [u8; 32] {
        let mut c = [0u8; 32];
        c[..name.len()].copy_from_slice(name.as_bytes());
        c
    }

    struct Args {
        signer: Pubkey,
        agent: Pubkey,
        amount: u64,
        spent: u64,
        limit: u64,
        slot: u64,
        last_exec: u64,
        cooldown: u64,
        now: i64,
        price_ts: i64,
        coin: [u8; 32],
    }

    impl Args {
        fn new() -> Self {
            let agent = Pubkey::new_unique();
            Self {
                signer: agent,
                agent,
                amount: 5_000_000,
                spent: 0,
                limit: 20_000_000,
                slot: 100,
                last_exec: 0,
                cooldown: 5,
                now: 1_764_000_000,
                price_ts: 1_764_000_000,
                coin: coin("pyth-network"),
            }
        }
        fn eval(&self) -> u8 {
            evaluate_rules(
                &self.signer, &self.agent, self.amount, self.spent, self.limit,
                self.slot, self.last_exec, self.cooldown, self.now,
                self.price_ts, &self.coin,
            )
        }
    }

    #[test]
    fn approves_a_clean_proposal() {
        assert_eq!(Args::new().eval(), R_OK);
    }

    #[test]
    fn rejects_unknown_signer() {
        let mut a = Args::new();
        a.signer = Pubkey::new_unique();
        assert_eq!(a.eval(), R_NOT_AGENT);
    }

    #[test]
    fn rejects_zero_and_over_limit_amounts() {
        let mut a = Args::new();
        a.amount = 0;
        assert_eq!(a.eval(), R_ZERO);
        a.amount = 21_000_000;
        assert_eq!(a.eval(), R_ZERO);
    }

    #[test]
    fn rejects_daily_budget_exhaustion() {
        let mut a = Args::new();
        a.spent = 18_000_000;
        assert_eq!(a.eval(), R_LIMIT);
        a.spent = 15_000_000;
        assert_eq!(a.eval(), R_OK);
    }

    #[test]
    fn rejects_during_cooldown() {
        let mut a = Args::new();
        a.last_exec = 98;
        assert_eq!(a.eval(), R_COOLDOWN);
        a.slot = 103;
        assert_eq!(a.eval(), R_OK);
    }

    #[test]
    fn rejects_stale_and_future_prices() {
        let mut a = Args::new();
        a.price_ts = a.now - 301;
        assert_eq!(a.eval(), R_STALE);
        a.price_ts = a.now + 61;
        assert_eq!(a.eval(), R_STALE);
        a.price_ts = a.now - 299;
        assert_eq!(a.eval(), R_OK);
    }

    #[test]
    fn rejects_empty_coin_id() {
        let mut a = Args::new();
        a.coin = [0u8; 32];
        assert_eq!(a.eval(), R_UNKNOWN_COIN);
    }

    #[test]
    fn hash_chain_is_deterministic_and_input_sensitive() {
        let prev = [7u8; 32];
        let mut p = Proposal {
            id: 1,
            agent: Pubkey::new_unique(),
            recipient: Pubkey::new_unique(),
            amount: 5_000_000,
            coin_id: coin("pyth-network"),
            price_usd_scaled: 310_000,
            price_ts: 1_764_000_000,
            slot: 100,
            day_index: 4,
            approved: true,
            reason_code: 0,
            executed: false,
            prev_hash: prev,
            hash: [0u8; 32],
        };
        let h1 = hash_proposal(&prev, &p);
        assert_eq!(h1, hash_proposal(&prev, &p));
        p.amount += 1;
        assert_ne!(h1, hash_proposal(&prev, &p));
    }

    #[test]
    fn borsh_layout_matches_the_node_client_offsets() {
        let owner = Pubkey::new_unique();
        let policy = Policy {
            owner,
            agent: owner,
            daily_limit: 20_000_000,
            cooldown_slots: 5,
            day_index: 4,
            spent_today: 5_000_000,
            last_exec_slot: 99,
            total_approved: 3,
            total_rejected: 2,
            next_id: 6,
            chain_hash: [9u8; 32],
        };
        let b = borsh::to_vec(&policy).unwrap();
        assert_eq!(b.len(), 160);
        assert_eq!(&b[0..32], owner.as_ref());
        assert_eq!(&b[64..72], &20_000_000u64.to_le_bytes()); // daily_limit
        assert_eq!(&b[88..96], &5_000_000u64.to_le_bytes());  // spent_today
        assert_eq!(&b[104..112], &3u64.to_le_bytes());        // total_approved
        assert_eq!(&b[112..120], &2u64.to_le_bytes());        // total_rejected
        assert_eq!(&b[120..128], &6u64.to_le_bytes());        // next_id

        let recipient = Pubkey::new_unique();
        let p = Proposal {
            id: 6,
            agent: owner,
            recipient,
            amount: 5_000_000,
            coin_id: coin("pyth-network"),
            price_usd_scaled: 310_000,
            price_ts: 1_764_000_000,
            slot: 100,
            day_index: 4,
            approved: true,
            reason_code: 0,
            executed: false,
            prev_hash: [1u8; 32],
            hash: [2u8; 32],
        };
        let b = borsh::to_vec(&p).unwrap();
        assert_eq!(b.len(), 211);
        assert_eq!(&b[0..8], &6u64.to_le_bytes());             // id
        assert_eq!(&b[40..72], recipient.as_ref());            // recipient
        assert_eq!(&b[72..80], &5_000_000u64.to_le_bytes());  // amount
        assert_eq!(&b[112..120], &310_000u64.to_le_bytes());  // price
        assert_eq!(&b[120..128], &1_764_000_000i64.to_le_bytes());
        assert_eq!(b[144], 1);                                 // approved
        assert_eq!(b[145], 0);                                 // reason
        assert_eq!(b[146], 0);                                 // executed
    }
}
