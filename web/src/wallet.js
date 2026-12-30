// Finds and uses browser wallets through the Wallet Standard
// (https://github.com/wallet-standard/wallet-standard), as EVE Vault is one.

const CHAIN = "sui:testnet";
const CONNECT = "standard:connect";
const DISCONNECT = "standard:disconnect";
const EVENTS = "standard:events";
const EXECUTE = "sui:signAndExecuteTransaction";

const wallets = new Map();
let onFound = () => {};

function register(...found) {
  for (const w of found) {
    // A wallet that fails must not stop the page.
    try {
      const usable = w?.features?.[CONNECT] && w.features[EXECUTE] && w.chains?.includes(CHAIN);
      if (usable && !wallets.has(w.name)) {
        wallets.set(w.name, w);
        onFound(w.name);
      }
    } catch (e) {
      console.error("a wallet failed to register", e);
    }
  }
  return () => {};
}

/** Calls `found` with the name of each wallet, now or when it appears. */
export function watch(found) {
  onFound = found;
  const api = Object.freeze({ register });
  window.addEventListener("wallet-standard:register-wallet", (e) => e.detail(api));
  window.dispatchEvent(new CustomEvent("wallet-standard:app-ready", { detail: api }));
}

function wallet(name) {
  const w = wallets.get(name);
  if (!w) throw new Error(`the wallet ${name} is gone`);
  return w;
}

/** The address of the wallet's account, or null. If `silent`, asks nothing. */
export async function connect(name, silent) {
  const { accounts } = await wallet(name).features[CONNECT].connect(silent ? { silent } : undefined);
  return accounts[0]?.address ?? null;
}

export async function disconnect(name) {
  await wallet(name).features[DISCONNECT]?.disconnect();
}

/** Calls `changed` with the address (or null) when the wallet's account changes. */
export function onChange(name, changed) {
  const w = wallet(name);
  w.features[EVENTS]?.on("change", (e) => {
    if (e.accounts) changed(w.accounts[0]?.address ?? null);
  });
}

/**
 * Has the wallet sign and send a transaction (its BCS in base64) as `address`.
 * Returns its digest.
 */
export async function execute(name, address, transaction) {
  const w = wallet(name);
  const account = w.accounts.find((a) => a.address === address);
  if (!account) throw new Error("the wallet has changed to another account");
  const result = await w.features[EXECUTE].signAndExecuteTransaction({
    transaction: { toJSON: async () => transaction },
    account,
    chain: CHAIN,
  });
  if (typeof result?.digest !== "string") throw new Error("the wallet did not say what it sent");
  return result.digest;
}
