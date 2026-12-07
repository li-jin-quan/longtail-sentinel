# LongTail Sentinel

**An AI agent that researches, monitors and proposes — but never touches your money.**

A Solana-based governance layer for AI trading agents, powered by CoinGecko market data. Built for the **Long Tail: a CoinGecko API Hackathon on Solana** (AI Agents track), December 2026.

**Live demo:** https://li-jin-quan.github.io/longtail-sentinel/ — no login, no wallet, no keys. Click through the decision flow and the three rejection scenarios.
**Demo video (53s):** [`docs/demo-video.mp4`](docs/demo-video.mp4)

---

## The problem

An AI agent with market data and a wallet key is one bad prompt away from draining the wallet. Most "AI trading agent" demos hand the model full signing authority and call that autonomy. That is not autonomy — it is an unguarded root key.

## The design

We split **decision** from **execution**:

| Role | Who | Can move funds? |
|---|---|---|
| Market eyes | CoinGecko API (`/coins/markets`) | No |
| Proposer | AI agent, registered key | No — proposes only |
| Governor | Solana program, deterministic code | Yes — the only authority |
| Vault | Program-derived account (PDA) | Held by program, not by any human or agent |

The agent reads long-tail assets (market-cap rank 101–300), picks one with sane volatility and real volume, and submits an on-chain proposal with a price snapshot. The governor independently checks four rules **in code, with no LLM in the loop**:

1. signer is the registered agent key
2. amount within the daily budget
3. cooldown slots since the last execution
4. price snapshot no older than 300 seconds

**Approvals and rejections are both written on-chain**, chained by SHA-256, so the full decision trail is auditable and tamper-evident. Only an approved proposal can call `execute`, which moves lamports from the vault PDA to the recipient via a signed CPI.

## How CoinGecko API is used

CoinGecko is the agent's **only market data source**. The agent calls `GET /api/v3/coins/markets?vs_currency=usd&order=market_cap_desc&per_page=300&page=1`, then filters to market-cap rank 101–300 with <9% 24h change and real volume. Price, market-cap rank, 24h change and volume all drive the long-tail selection.

Each proposal carries the CoinGecko price as `USD × 10⁶` plus a Unix timestamp. That snapshot is committed into the on-chain hash chain as proof of what the agent saw when it decided. When the network is unreachable, the agent falls back to a **clearly labelled sample snapshot** and prints that label — it never presents sample data as live.

CoinGecko is a decision input, **never** a trust anchor for fund movement — the governor does not depend on an external price feed to enforce its budget rules.

Market data by CoinGecko.

## How Solana is used

The governor is a native SBF program (`solana-program` 2.3), compiled with `cargo-build-sbf`. PDA-derived policy / vault / proposal accounts give the program sole custody of funds and make every rule enforcement verifiable on-chain. Proposals are Borsh-serialized into program accounts; `execute` moves lamports from the vault PDA through a signed CPI. Devnet-ready.

The agent side uses `@solana/web3.js` to submit proposals and read governor state. Every decision, including rejections, is written into a SHA-256 hash chain on-chain, so the audit trail is deterministic and tamper-evident.

## Screenshots

| | |
|---|---|
| ![Approved decision](docs/screenshots/01-approved-decision.jpg) | ![Governor rejects over-budget proposal](docs/screenshots/02-budget-rejection.jpg) |
| Approved: agent proposes, governor signs, PDA pays. | Rejected: agent still proposes, governor refuses. |
| ![Governor state](docs/screenshots/03-governor-state.jpg) | |
| Four enforced rules + live governor state. | |

## Repository layout

```
program/           Rust SBF governor (entrypoint + 4 instructions)
  src/lib.rs       Policy / Proposal state, hash chain, deterministic rules,
                   9 unit tests: rule branches, hash chain, borsh layout
agent/             Node.js agent CLI
  coingecko.mjs    CoinGecko client + labelled offline sample snapshot
  sentinel.mjs     demo / init / propose / execute / status
  .env.example     Configuration template (no real keys)
  E2E keys are gitignored — see "Local test" below
web/index.html     Single-file dashboard: market view, decision trace, governor state
docs/PLAN.md       Build plan, track rules, honest scope notes
docs/demo-video.mp4  53-second demo
docs/screenshots/  Three product screenshots
```

## Quick start

```bash
# Agent demo (no network, no keys, no chain)
cd agent
npm install
OFFLINE=1 npm run demo
```

The demo prints a full decision trace, including three hostile inputs (stale price, exhausted budget, unknown signer) and how the same governor rejects them.

### Live CoinGecko data

Set `COINGECKO_KEY` to your CoinGecko API key (Analyst plan key works). Without it, the public endpoint is used; if the network is blocked, the agent falls back to a clearly-labelled sample snapshot and says so in its output.

### On-chain (devnet)

```bash
# 1. build + deploy
cd program
cargo-build-sbf
solana program deploy --program-id <program-keypair> target/deploy/sentinel_governor.so

# 2. configure the agent
export PROGRAM_ID=<deployed program id>
export RPC_URL=https://api.devnet.solana.com
export KEYPAIR=<path to agent keypair json>
export OWNER=<owner pubkey>
export RECIPIENT=<recipient pubkey>

node agent/sentinel.mjs init
node agent/sentinel.mjs status
node agent/sentinel.mjs propose
node agent/sentinel.mjs execute 1
```

Fund the vault PDA (derived as `["vault", policy_pda]`) before executing so the program has lamports to move.

### Local test (no validator, no system privileges)

```bash
cd program
cargo test --lib
```

Nine unit tests verify every governor branch (valid, unknown signer, zero/over-limit amount, budget exhaustion, cooldown, stale/future price, empty coin id), hash-chain determinism and input sensitivity, and that the Borsh byte layout matches the offsets the Node client reads.

Note: `solana-test-validator` needs `SeLockMemoryPrivilege` on Windows, and LiteSVM's `blst` dependency fails to assemble with the local LLVM `ml` toolchain. Neither requires changing the project code; the pure-rule tests give the same branch coverage without touching system configuration.

## Honest scope notes

- The demo uses **sample snapshot** market data when offline. The label is printed in the agent output and in the UI. Live mode calls the real CoinGecko endpoint.
- Amounts on devnet are deliberately tiny (0.005 SOL per proposal, 0.02 SOL daily cap).
- This is a governance primitive, not a trading strategy. It proves an agent can be given market intelligence without being given custody.
- No KYC, no wallet connection, and no personal data are required to run the demo.
- The on-chain program is compiled and unit-tested; it has **not** been deployed to devnet for this submission. The submission does not claim a live deployment.

## License

MIT
