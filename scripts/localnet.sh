#!/usr/bin/env bash
# Start a throwaway local validator (this machine only) for the simulation:
#   - globber, upgradeable, with the localnet wallet as upgrade authority (initialize_config checks it)
#   - the real Raydium CPMM program plus its config-0, fee-receiver and native-mint accounts
#     (read-only mainnet snapshots in tests-litesvm/fixtures)
# Build first with: (cd programs/globber && cargo build-sbf --arch v3)
# Localnet keys live in keys/localnet/ (gitignored, throwaway). Ledger: test-ledger/ (gitignored).
# Never touches ~/.config/solana or any real cluster.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
K="$ROOT/keys/localnet"
FX="$ROOT/tests-litesvm/fixtures"
mkdir -p "$K/accounts"
chmod 700 "$ROOT/keys" "$K"

[ -f "$K/wallet.json" ] || solana-keygen new --no-bip39-passphrase -s -o "$K/wallet.json" >/dev/null
WALLET="$(solana-keygen pubkey "$K/wallet.json")"
cat > "$K/solana-cli.yml" <<YML
json_rpc_url: "http://127.0.0.1:8899"
websocket_url: ""
keypair_path: $K/wallet.json
commitment: confirmed
YML

# Account snapshots as validator JSON files.
python3 - "$FX" "$K/accounts" <<'PY'
import base64, json, sys
fx, out = sys.argv[1], sys.argv[2]
spl = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
rent = lambda n: (n + 128) * 6960
for name, pubkey, owner in [
    ("amm_config_0", "D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2", "CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C"),
    ("create_pool_fee_receiver", "DNXgeM9EiiaAbaWvwjHj9fQQLAX5ZsfHyvmYUNRAdNC8", spl),
    ("native_mint", "So11111111111111111111111111111111111111112", spl),
]:
    data = open(f"{fx}/{name}.bin", "rb").read()
    lamports = rent(len(data))
    if name == "create_pool_fee_receiver":  # native account: lamports = rent reserve + amount
        lamports += int.from_bytes(data[64:72], "little")
    json.dump({"pubkey": pubkey, "account": {"lamports": lamports, "data": [base64.b64encode(data).decode(), "base64"],
               "owner": owner, "executable": False, "rentEpoch": 0, "space": len(data)}}, open(f"{out}/{name}.json", "w"))
PY

echo "localnet wallet: $WALLET (config $K/solana-cli.yml)"
cd "$ROOT"
exec solana-test-validator --reset --quiet --ledger "$ROOT/test-ledger" --mint "$WALLET" \
  --upgradeable-program BoDkFk8p1crfAc43ZFdfvH7Xp1bqW37TG4wsEBg4MPM7 "$ROOT/target/deploy/globber.so" "$WALLET" \
  --bpf-program CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C "$FX/raydium_cpmm.so" \
  --account D4FPEruKEHrG5TenZ2mpDGEfu1iUvTiqBxvpU8HLBvC2 "$K/accounts/amm_config_0.json" \
  --account DNXgeM9EiiaAbaWvwjHj9fQQLAX5ZsfHyvmYUNRAdNC8 "$K/accounts/create_pool_fee_receiver.json" \
  --account So11111111111111111111111111111111111111112 "$K/accounts/native_mint.json"
