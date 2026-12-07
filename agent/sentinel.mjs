/**
 * LongTail Sentinel — agent CLI.
 *
 * Flow: CoinGecko markets -> long-tail pick -> on-chain proposal ->
 * deterministic governor decision -> (only if approved) execution.
 *
 * The agent never holds or moves funds by itself. It signs proposals with a
 * registered agent key; the vault is a program PDA and the governor re-checks
 * every rule on-chain before a single lamport can leave it.
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  Connection,
  Keypair,
  PublicKey,
  Transaction,
  TransactionInstruction,
  SystemProgram,
  LAMPORTS_PER_SOL,
  clusterApiUrl,
} from "@solana/web3.js";
import { fetchMarkets, decide } from "./coingecko.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PROGRAM_ID = new PublicKey(
  process.env.PROGRAM_ID || "11111111111111111111111111111111",
);
const RPC_URL = process.env.RPC_URL || clusterApiUrl("devnet");
const DEFAULT_AMOUNT = Number(process.env.AMOUNT_LAMPORTS || 5_000_000); // 0.005 SOL
const DAILY_LIMIT = Number(process.env.DAILY_LIMIT_LAMPORTS || 20_000_000); // 0.02 SOL
const COOLDOWN_SLOTS = Number(process.env.COOLDOWN_SLOTS || 5);
const REASON_TEXT = {
  0: "APPROVED",
  1: "REJECTED · signer is not the registered agent",
  2: "REJECTED · daily budget exhausted",
  3: "REJECTED · cooldown active",
  4: "REJECTED · price snapshot too old (>300s)",
  5: "REJECTED · invalid amount",
  6: "REJECTED · missing coin id",
};

function u64le(n) {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(BigInt(n));
  return b;
}

function loadKeypair(keypairPath) {
  if (!keypairPath) throw new Error("set KEYPAIR=/path/to/keypair.json");
  const raw = JSON.parse(fs.readFileSync(path.resolve(keypairPath), "utf8"));
  return Keypair.fromSecretKey(Uint8Array.from(raw));
}

/** Local decision mirror — same rules as the on-chain program. Used by `demo`. */
function evaluate({ signer, expectedAgent, amount, spent, limit, ageSeconds, cooldownAvailable, coinId }) {
  if (signer !== expectedAgent) return 1;
  if (amount === 0 || amount > limit) return 5;
  if (spent + amount > limit) return 2;
  if (!cooldownAvailable) return 3;
  if (ageSeconds > 300 || ageSeconds < -60) return 4;
  if (!coinId || coinId.length === 0) return 6;
  return 0;
}

function encodeInitialize(agent, dailyLimit, cooldownSlots) {
  const b = Buffer.alloc(49);
  b.writeUInt8(0, 0);
  agent.toBuffer().copy(b, 1);
  b.writeBigUInt64LE(BigInt(dailyLimit), 33);
  b.writeBigUInt64LE(BigInt(cooldownSlots), 41);
  return b;
}

function encodePropose(recipient, amount, coinId, priceScaled, priceTs) {
  const coin = Buffer.from(coinId, "utf8");
  const b = Buffer.alloc(50 + coin.length + 16);
  let o = 0;
  b.writeUInt8(2, o++);
  recipient.toBuffer().copy(b, o); o += 32;
  b.writeBigUInt64LE(BigInt(amount), o); o += 8;
  b.writeUInt8(coin.length, o++); coin.copy(b, o); o += coin.length;
  b.writeBigUInt64LE(BigInt(priceScaled), o); o += 8;
  b.writeBigInt64LE(BigInt(priceTs), o); o += 8;
  return b.subarray(0, o);
}

function encodeExecute(id) {
  const b = Buffer.alloc(9);
  b.writeUInt8(3, 0);
  b.writeBigUInt64LE(BigInt(id), 1);
  return b;
}

async function send(ix, signers, label) {
  const connection = new Connection(RPC_URL, "confirmed");
  const tx = new Transaction().add(ix);
  const sig = await connection.sendTransaction(tx, signers);
  await connection.confirmTransaction(sig, "confirmed");
  console.log(`${label} · signature ${sig}`);
  console.log(`  explorer: https://explorer.solana.com/tx/${sig}?cluster=devnet`);
  return sig;
}

async function cmdDemo() {
  const { coins, live, source } = await fetchMarkets({ offline: process.env.OFFLINE === "1" });
  const pick = decide(coins);
  if (!pick) throw new Error("no long-tail candidate found");
  const now = Math.floor(Date.now() / 1000);
  const priceScaled = Math.round(pick.current_price * 1_000_000);
  const args = {
    signer: "agent-registered",
    expectedAgent: "agent-registered",
    amount: DEFAULT_AMOUNT,
    spent: 0,
    limit: DAILY_LIMIT,
    ageSeconds: live ? 2 : 90,
    cooldownAvailable: true,
    coinId: pick.id,
  };
  let reason = evaluate(args);

  console.log("\n╔═══════════════════════════════════════════════════════╗");
  console.log("║  LongTail Sentinel · agent decision trace           ║");
  console.log("╚═══════════════════════════════════════════════════════╝");
  console.log(`market data : ${source}`);
  console.log(`pick        : ${pick.name} (${pick.symbol.toUpperCase()}) · rank #${pick.market_cap_rank}`);
  console.log(`price       : $${pick.current_price} · 24h ${pick.price_change_percentage_24h > 0 ? "+" : ""}${pick.price_change_percentage_24h}%`);
  console.log(`volume 24h  : $${(pick.total_volume / 1e6).toFixed(1)}M`);
  console.log(`proposal    : ${DEFAULT_AMOUNT} lamports (${(DEFAULT_AMOUNT / LAMPORTS_PER_SOL).toFixed(3)} SOL) from vault PDA`);
  console.log(`price proof : ${priceScaled} (USD × 1e6) · ts ${now}`);
  console.log(`governor    : ${REASON_TEXT[reason]}`);
  console.log(`budget      : 0 / ${DAILY_LIMIT} lamports used today\n`);

  // Show that a tampered/old snapshot is rejected by the same rules.
  const stale = evaluate({ ...args, ageSeconds: 901 });
  const overspend = evaluate({ ...args, spent: DAILY_LIMIT });
  const rogue = evaluate({ ...args, signer: "unknown-key" });
  console.log("  same governor, hostile inputs:");
  console.log(`    stale price (15 min old)  -> ${REASON_TEXT[stale]}`);
  console.log(`    budget already exhausted  -> ${REASON_TEXT[overspend]}`);
  console.log(`    unknown signer            -> ${REASON_TEXT[rogue]}`);
  console.log("\n  the agent proposed. the chain decided. no key can move the vault.\n");
}

async function cmdStatus() {
  const connection = new Connection(RPC_URL, "confirmed");
  const ownerArg = process.env.OWNER;
  if (!ownerArg) throw new Error("set OWNER=<owner pubkey>");
  const owner = new PublicKey(ownerArg);
  const [policy] = PublicKey.findProgramAddressSync(
    [Buffer.from("policy"), owner.toBuffer()], PROGRAM_ID,
  );
  const info = await connection.getAccountInfo(policy);
  if (!info) throw new Error(`policy not found: ${policy.toBase58()}`);
  const d = info.data;
  const rd = (o) => d.readBigUInt64LE(o);
  console.log(`policy      : ${policy.toBase58()}`);
  console.log(`owner       : ${new PublicKey(d.subarray(0, 32)).toBase58()}`);
  console.log(`agent       : ${new PublicKey(d.subarray(32, 64)).toBase58()}`);
  console.log(`daily limit : ${rd(64)} lamports`);
  console.log(`spent today : ${rd(88)} lamports`);
  console.log(`approved    : ${rd(104)} · rejected: ${rd(112)}`);
  console.log(`next id     : ${rd(120)}`);
}

async function cmdInit() {
  const owner = loadKeypair(process.env.KEYPAIR);
  const agent = new PublicKey(process.env.AGENT || owner.publicKey.toBase58());
  const [policy] = PublicKey.findProgramAddressSync(
    [Buffer.from("policy"), owner.publicKey.toBuffer()], PROGRAM_ID,
  );
  const [vault] = PublicKey.findProgramAddressSync(
    [Buffer.from("vault"), policy.toBuffer()], PROGRAM_ID,
  );
  const ix = new TransactionInstruction({
    programId: PROGRAM_ID,
    keys: [
      { pubkey: owner.publicKey, isSigner: true, isWritable: true },
      { pubkey: policy, isSigner: false, isWritable: true },
      { pubkey: vault, isSigner: false, isWritable: true },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
    ],
    data: encodeInitialize(agent, DAILY_LIMIT, COOLDOWN_SLOTS),
  });
  console.log(`policy : ${policy.toBase58()}`);
  console.log(`vault  : ${vault.toBase58()}`);
  await send(ix, [owner], "initialize");
}

async function cmdPropose() {
  const agent = loadKeypair(process.env.KEYPAIR);
  const recipient = new PublicKey(process.env.RECIPIENT || agent.publicKey.toBase58());
  const owner = new PublicKey(process.env.OWNER || agent.publicKey.toBase58());
  const [policy] = PublicKey.findProgramAddressSync(
    [Buffer.from("policy"), owner.toBuffer()], PROGRAM_ID,
  );
  const connection = new Connection(RPC_URL, "confirmed");
  const info = await connection.getAccountInfo(policy);
  if (!info) throw new Error("policy not found — run init first");
  const id = Number(info.data.readBigUInt64LE(120));
  const [proposal] = PublicKey.findProgramAddressSync(
    [Buffer.from("proposal"), policy.toBuffer(), u64le(id)], PROGRAM_ID,
  );

  const { coins, live, source } = await fetchMarkets({ apiKey: process.env.COINGECKO_KEY });
  const pick = decide(coins);
  if (!pick) throw new Error("no long-tail candidate");
  const priceScaled = Math.round(pick.current_price * 1_000_000);
  const ts = Math.floor(Date.now() / 1000);

  const ix = new TransactionInstruction({
    programId: PROGRAM_ID,
    keys: [
      { pubkey: agent.publicKey, isSigner: true, isWritable: true },
      { pubkey: policy, isSigner: false, isWritable: true },
      { pubkey: proposal, isSigner: false, isWritable: true },
      { pubkey: new PublicKey("SysvarC1ock11111111111111111111111111"), isSigner: false, isWritable: false },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
    ],
    data: encodePropose(recipient, DEFAULT_AMOUNT, pick.id, priceScaled, ts),
  });
  console.log(`market  : ${source} → ${pick.name} $${pick.current_price}`);
  console.log(`proposal: ${proposal.toBase58()} (id ${id})`);
  await send(ix, [agent], "propose");
}

async function cmdExecute() {
  const caller = loadKeypair(process.env.KEYPAIR);
  const owner = new PublicKey(process.env.OWNER || caller.publicKey.toBase58());
  const id = Number(process.argv[3] || 1);
  const [policy] = PublicKey.findProgramAddressSync(
    [Buffer.from("policy"), owner.toBuffer()], PROGRAM_ID,
  );
  const [vault] = PublicKey.findProgramAddressSync(
    [Buffer.from("vault"), policy.toBuffer()], PROGRAM_ID,
  );
  const [proposal] = PublicKey.findProgramAddressSync(
    [Buffer.from("proposal"), policy.toBuffer(), u64le(id)], PROGRAM_ID,
  );
  const connection = new Connection(RPC_URL, "confirmed");
  const info = await connection.getAccountInfo(proposal);
  if (!info) throw new Error(`proposal ${id} not found`);
  const d = info.data;
  const recipient = new PublicKey(d.subarray(40, 72));
  const ix = new TransactionInstruction({
    programId: PROGRAM_ID,
    keys: [
      { pubkey: caller.publicKey, isSigner: true, isWritable: true },
      { pubkey: policy, isSigner: false, isWritable: true },
      { pubkey: proposal, isSigner: false, isWritable: true },
      { pubkey: vault, isSigner: false, isWritable: true },
      { pubkey: recipient, isSigner: false, isWritable: true },
      { pubkey: SystemProgram.programId, isSigner: false, isWritable: false },
    ],
    data: encodeExecute(id),
  });
  console.log(`execute : proposal ${id} → ${recipient.toBase58()}`);
  await send(ix, [caller], "execute");
}

const command = process.argv[2] || "demo";
const commands = {
  demo: cmdDemo,
  status: cmdStatus,
  init: cmdInit,
  propose: cmdPropose,
  execute: cmdExecute,
};
if (!commands[command]) {
  console.error(`unknown command: ${command}`);
  console.error(`available: ${Object.keys(commands).join(", ")}`);
  process.exit(1);
}
await commands[command]();
