# Bitcoin backend for Liana on k3s

This runs the server side that Liana users need: a full Bitcoin Core node and an
Electrum server (electrs). Liana itself stays a desktop app: each person runs it on
their own computer with their own signing device, and points it at this node.

The node also serves BIP157/158 compact block filters (P2P) and Bitcoin Core's
REST interface, for light clients such as a browser wallet.

Everything is reachable only through your Tailscale network. Nothing is exposed to
the public internet.

## What gets deployed

| Piece | Image | Disk | Ports |
|---|---|---|---|
| bitcoind (full node, `blockfilterindex=1`, `peerblockfilters=1`, `rest=1`) | `bitcoin/bitcoin:32.1` | ~1 TiB | 8332 RPC + REST, 8333 P2P |
| electrs | `getumbrel/electrs:v0.12.0` | ~150 GiB | 50001 Electrum (TCP) |
| Tailscale services `liana-node` and `bitcoind` | Tailscale operator | | tailnet only |

Requirements: k3s, about 1.2 TB of SSD (spinning disks make the initial sync take weeks),
4+ GB of RAM spare, and the
[Tailscale Kubernetes operator](https://tailscale.com/kb/1236/kubernetes-operator) installed.

The `bitcoin/bitcoin` images are community built (unofficial) from release binaries whose
signatures are checked in CI. If you'd rather not trust them, build your own image from
verified bitcoincore.org binaries and change the `image:` line.

## 1. Create the RPC credentials

electrs logs into bitcoind with a username and password. Bitcoin Core only stores a salted
hash of the password (`rpcauth`).

```sh
PASS=$(openssl rand -hex 32)
curl -sO https://raw.githubusercontent.com/bitcoin/bitcoin/master/share/rpcauth/rpcauth.py
RPCAUTH=$(python3 rpcauth.py electrs "$PASS" | grep '^rpcauth=' | cut -d= -f2-)

kubectl create namespace bitcoin
kubectl -n bitcoin create secret generic bitcoind-rpc \
  --from-literal=rpcauth="$RPCAUTH" \
  --from-literal=electrs-auth="electrs:$PASS"
```

## 2. Deploy

```sh
kubectl apply -k contrib/k3s
kubectl -n bitcoin logs -f statefulset/bitcoind
```

The initial sync takes from one to several days, depending on your CPU and disk. Building
the block filter index adds a few hours. electrs starts indexing once bitcoind is synced
(a few more hours). Once the sync is done you can lower `dbcache` in `bitcoind-config.yaml`.

Signet instead of mainnet: add `signet=1` to `bitcoin.conf` and move the other options
under a `[signet]` section, change the ports to 38332/38333, and set
`ELECTRS_NETWORK=signet`.

## 3. Give friends access

1. In the Tailscale admin console, [share](https://tailscale.com/kb/1084/sharing) the
   `liana-node` machine (and `bitcoind` if they need the filters or REST) with each friend.
   Use an ACL so they can reach only these ports.
2. Each friend installs [Liana](https://github.com/wizardsardine/liana/releases) and, when
   choosing the node, picks **Electrum** with the address `tcp://liana-node:50001` (or the full
   MagicDNS name, such as `liana-node.your-tailnet.ts.net`). The traffic is already encrypted by
   Tailscale, so plain TCP is fine.

## 4. Set up the multisig wallet

One person creates the wallet in Liana and adds every participant's key (`xpub` from their
hardware wallet). Each participant then imports the same descriptor. Back up the descriptor:
without it, the funds can't be recovered.

To spend, one person creates the transaction (PSBT) and exports it to a file, each co-signer
imports it, signs it with their device and passes it on, and the last signer broadcasts it.

## Security notes

- No private keys ever live on this cluster. It only sees public data.
- Whoever runs the node can see every connected wallet's addresses and balances.
- The REST interface has no authentication and is served on the RPC port. Only expose
  port 8332 to people you trust, and keep it off the public internet.
- The REST interface can't broadcast transactions. Broadcasting needs RPC
  (`sendrawtransaction`) or Electrum, so a browser wallet will need a small proxy for that.
