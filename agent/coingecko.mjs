/**
 * CoinGecko market data client.
 *
 * The agent uses CoinGecko as its market eyes: it picks a long-tail asset
 * (market-cap rank 101-300), reads the live USD price, and writes a signed
 * price snapshot into the on-chain proposal. The governor never trusts the
 * agent for money movement — it only checks deterministic rules.
 *
 * If the network is unavailable (common on locked-down machines), the agent
 * falls back to a clearly-labelled sample snapshot so the demo still runs.
 */

const API = "https://api.coingecko.com/api/v3/coins/markets";

/** Sample data, NOT live prices. Offline demo only. */
export const DEMO_SNAPSHOT = {
  source: "CoinGecko /coins/markets — SAMPLE SNAPSHOT (offline demo)",
  captured_at: "2026-12-07T05:00:00Z",
  coins: [
    { id: "arbitrum", symbol: "arb", name: "Arbitrum", current_price: 0.412, market_cap_rank: 45, price_change_percentage_24h: 2.1, total_volume: 310_000_000 },
    { id: "optimism", symbol: "op", name: "Optimism", current_price: 1.18, market_cap_rank: 52, price_change_percentage_24h: -1.4, total_volume: 240_000_000 },
    { id: "injective-protocol", symbol: "inj", name: "Injective", current_price: 12.4, market_cap_rank: 68, price_change_percentage_24h: 3.7, total_volume: 180_000_000 },
    { id: "sui", symbol: "sui", name: "Sui", current_price: 2.61, market_cap_rank: 74, price_change_percentage_24h: 1.2, total_volume: 520_000_000 },
    { id: "aptos", symbol: "apt", name: "Aptos", current_price: 5.94, market_cap_rank: 81, price_change_percentage_24h: -0.8, total_volume: 140_000_000 },
    { id: "jupiter-exchange-solana", symbol: "jup", name: "Jupiter", current_price: 0.83, market_cap_rank: 103, price_change_percentage_24h: 4.2, total_volume: 96_000_000 },
    { id: "raydium", symbol: "ray", name: "Raydium", current_price: 3.71, market_cap_rank: 118, price_change_percentage_24h: 1.9, total_volume: 78_000_000 },
    { id: "render-token", symbol: "rndr", name: "Render", current_price: 4.12, market_cap_rank: 126, price_change_percentage_24h: -2.3, total_volume: 88_000_000 },
    { id: "pyth-network", symbol: "pyth", name: "Pyth Network", current_price: 0.31, market_cap_rank: 142, price_change_percentage_24h: 0.6, total_volume: 61_000_000 },
    { id: "jito-governance-token", symbol: "jito", name: "Jito", current_price: 2.24, market_cap_rank: 159, price_change_percentage_24h: 2.8, total_volume: 44_000_000 },
    { id: "starknet", symbol: "strk", name: "Starknet", current_price: 0.29, market_cap_rank: 173, price_change_percentage_24h: -3.1, total_volume: 39_000_000 },
    { id: "immutable-x", symbol: "imx", name: "Immutable", current_price: 1.16, market_cap_rank: 188, price_change_percentage_24h: 0.9, total_volume: 52_000_000 },
    { id: "dogwifcoin", symbol: "wif", name: "dogwifhat", current_price: 1.43, market_cap_rank: 201, price_change_percentage_24h: 5.6, total_volume: 71_000_000 },
    { id: "worldcoin-wld", symbol: "wld", name: "Worldcoin", current_price: 1.82, market_cap_rank: 216, price_change_percentage_24h: -1.1, total_volume: 47_000_000 },
    { id: "pepe", symbol: "pepe", name: "Pepe", current_price: 0.00000981, market_cap_rank: 243, price_change_percentage_24h: 6.3, total_volume: 110_000_000 },
    { id: "bonk", symbol: "bonk", name: "Bonk", current_price: 0.0000214, market_cap_rank: 267, price_change_percentage_24h: 3.4, total_volume: 58_000_000 },
  ],
};

function normalise(raw) {
  return raw.map((c) => ({
    id: c.id,
    symbol: c.symbol,
    name: c.name,
    current_price: c.current_price ?? 0,
    market_cap_rank: c.market_cap_rank ?? 9999,
    price_change_percentage_24h: c.price_change_percentage_24h ?? 0,
    total_volume: c.total_volume ?? 0,
  }));
}

/**
 * @returns {Promise<{coins: Array, live: boolean, source: string}>}
 */
export async function fetchMarkets({ apiKey = "", offline = false, timeoutMs = 8000 } = {}) {
  if (!offline) {
    const url = new URL(API);
    url.search = new URLSearchParams({
      vs_currency: "usd",
      order: "market_cap_desc",
      per_page: "300",
      page: "1",
      sparkline: "false",
      price_change_percentage: "24h",
    }).toString();
    const headers = { accept: "application/json", "user-agent": "longtail-sentinel/0.1" };
    if (apiKey) headers["x-cg-pro-api-key"] = apiKey;
    try {
      const res = await fetch(url, { headers, signal: AbortSignal.timeout(timeoutMs) });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const json = await res.json();
      if (!Array.isArray(json) || json.length === 0) throw new Error("empty response");
      return { coins: normalise(json), live: true, source: "CoinGecko live API" };
    } catch (err) {
      process.stderr.write(`[coingecko] live fetch failed (${err.message}); using sample snapshot\n`);
    }
  }
  return {
    coins: normalise(DEMO_SNAPSHOT.coins),
    live: false,
    source: DEMO_SNAPSHOT.source,
  };
}

/** Long tail = rank 101-300, sane volatility, real volume. */
export function pickLongTail(coins, { minRank = 101, maxRank = 300, limit = 6 } = {}) {
  return coins
    .filter(
      (c) =>
        c.market_cap_rank >= minRank &&
        c.market_cap_rank <= maxRank &&
        c.total_volume > 1_000_000 &&
        Math.abs(c.price_change_percentage_24h) < 9,
    )
    .sort((a, b) => b.total_volume - a.total_volume)
    .slice(0, limit);
}

/** Deterministic pick: best liquidity with a modest positive move. */
export function decide(coins) {
  const candidates = pickLongTail(coins);
  if (candidates.length === 0) return null;
  const scored = candidates.map((c) => ({
    ...c,
    score: Math.log10(c.total_volume) - Math.abs(c.price_change_percentage_24h) * 0.12,
  }));
  scored.sort((a, b) => b.score - a.score);
  return scored[0];
}
