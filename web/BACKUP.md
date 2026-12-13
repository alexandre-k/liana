# Automatic backup to Google Drive and iCloud

## What is backed up

To recover funds, a Liana wallet needs two things:

1. **The seed of each signing device.** It never leaves the device and is never backed up by
   this app. Friends keep it on paper or metal, as the device asks.
2. **The wallet descriptor.** It describes the spending paths and the timelocked recovery path.
   Without it, even the right keys can't find the coins or build a recovery transaction.

The app backs up the descriptor, encrypted with BIP138 exactly as desktop Liana's "encrypted
descriptor" export does (`web/core/src/backup.rs`, mirroring `export_encrypted_descriptor` in
`liana-gui/src/export.rs`). Anyone holding one of the wallet's keys can decrypt it, nobody else
can, so it is safe in a cloud drive. The file is a standard `.bip138` file that upstream desktop
Liana can import, so a friend can always restore without this web app.

Labels (names given to coins and payments) are useful but not needed for recovery. They are a
later addition, as a second encrypted file.

## When

- At wallet creation or import: the wallet is not usable until one backup has succeeded (or
  the friend explicitly downloads the file instead).
- When the descriptor changes: never for an existing wallet, so in practice once per wallet.
- Labels, once added: after changes, at most once a day.

## Google Drive

Fully automatic, from the browser, with no server in between.

- Google Identity Services token client, scope `drive.file`: the app can only see files it
  created. The backup is a visible file such as `Liana - <wallet name>.bip138`, so it can be
  downloaded and imported into desktop Liana.
- Needs one-time setup by the operator: a Google Cloud project with an OAuth client ID of type
  "Web application", with the app's domain as an authorized JavaScript origin.
- Restore: sign in with Google in the app, pick the file, decrypt with a signing device's key.

## iCloud

There is no web API for iCloud Drive. Two options:

- **Share sheet (built, `app/static/cloud.js`):** the app hands the file to iOS's share sheet
  (Web Share API), and the friend taps "Save to Files", then iCloud Drive. One tap, free, no
  setup by the operator, works in a home-screen web app, and the file is visible in Files for
  desktop restore. Not automatic: sharing needs a tap.
- **CloudKit JS (not built):** automatic backup to the friend's iCloud through Apple's CloudKit
  web API, after "Sign in with Apple". Needs an Apple Developer Program membership and a
  CloudKit container. The file lives in the app's container, not in iCloud Drive, so restores go
  through this app.

How the share sheet backup works:

- Offered on iPhones and iPads where the share sheet takes files (`navigator.canShare`).
  `<meta name="liana-icloud-backup">` in `index.html` (`LIANA_ICLOUD_BACKUP` in `build.sh`):
  empty for that default, `on` for every browser (a download where the share sheet can't take
  files, useful to test on a desktop), `off` for none.
- Same file as the Google Drive backup, with the same optional passphrase encryption (on by
  default for iCloud), but its own passphrase setting and key (`backup-icloud` in the
  `liana-cloud` IndexedDB), so either drive can be turned off alone.
- The files are made before the "Save to Files" tap, because Safari opens the share sheet only
  from the tap itself, with nothing awaited before it.
- The app remembers a digest of each wallet's backup (without its date) when it was saved. When
  a wallet's backup changes (labels, settings), the backup button turns amber, "iCloud backup:
  save needed", until the friend saves it again. A closed share sheet counts as not saved. iOS
  doesn't say where the file went, so "saved" means the share sheet finished.
- Restore: the wallet import screen's restore entry ("Restore from iCloud Drive", or "from
  Google Drive or iCloud" when both are on) opens the file picker, which shows iCloud Drive,
  asks for the passphrase if the file is encrypted, then runs Liana's own import. An unencrypted
  file also imports with Liana's own "Import a backup", here or in desktop Liana.

## Security notes

- Backups are encrypted on the device before upload; the operator's server never sees them.
- OAuth tokens stay in the browser and only carry the `drive.file` scope.
- The descriptor is privacy-sensitive (it reveals every address of the wallet), which is why it
  is never uploaded unencrypted.
