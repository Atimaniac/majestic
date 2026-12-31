# Majestic

**A security-focused web browser for Windows 11, written in Rust.** Your sessions, cookies and passwords are encrypted on disk, locked to your computer's TPM chip, and kept away from other programs running on your own account.

![Start screen](zrzuty/1-start.png)

The interface is built with Rust and [Slint](https://slint.dev). Pages are rendered by [Ladybird](https://ladybird.org), an independent engine that is not based on Chromium, Gecko or WebKit. Ads and trackers are blocked with `adblock-rust`, using the filter lists Brave uses.

> Majestic is a prototype and Ladybird is still in alpha. The security design has not been independently audited. The interface is currently in Polish.

## Security

Most account theft today does not start with a guessed password. Malware running on the victim's own account copies the browser's cookies and saved passwords, and the attacker walks straight into the logged-in session. Majestic is designed around that threat.

| Attack | What Majestic does |
|---|---|
| The profile folder is copied to another computer | Encrypted databases, with a key locked by the TPM and by your Windows account |
| Another program on your account reads your cookies or passwords | The guard service gives the key only to the Majestic window it started itself *(installer version)* |
| Another program reads or modifies the browser's memory | Every Majestic and engine process and thread is closed to it from the moment it starts |
| A stolen cookie is used on another machine | Device-bound sessions: renewing it needs a signature from your TPM *(on websites that support it)* |
| Someone sits down at your unlocked computer | The password vault has its own PIN and locks itself |

### Encrypted sessions and site data

Cookies, localStorage and IndexedDB are stored in databases encrypted with **AES-256** and authenticated against tampering (SQLCipher 4 format). Plain databases from older Majestic versions are encrypted on first start.

### Keys locked to your hardware

The profile key is sealed by the **TPM**, when the computer has one, and by your Windows account. The TPM key never leaves the chip, so a copied profile is useless elsewhere.

### The Majestic guard

The installer adds a small Windows service that holds a second key for your sessions, password vault and account.

- It launches the Majestic window itself and hands the key **only to that process**. Any other program that asks is refused.
- The window starts with a clean environment and closed to other programs from its first instruction.
- Program files live in Program Files, where they cannot be replaced without administrator rights.

### Device-bound sessions

Majestic implements the core of [Device Bound Session Credentials](https://w3c.github.io/webappsec-dbsc/). A website that supports the standard issues short-lived cookies, and each renewal must be signed by a P-256 key held by your TPM. A stolen cookie soon stops working. Websites that do not support it behave as before.

### Password vault

- Optional PIN or passphrase, stretched with **Argon2id** and encrypted with **XChaCha20-Poly1305**.
- Locks after 5 minutes without use, when Windows is locked, and on demand.
- Fills a login only when you click the key icon, and only on the exact address it was saved for.
- A forgotten PIN cannot be recovered.

### End-to-end encrypted backup

The optional Google Drive backup is encrypted with your own password **before** it leaves the computer. It goes to a hidden app folder, and Majestic cannot see your other Drive files.

### Private connections

- **HTTPS-only mode**, on by default. Every website is opened over an encrypted connection. If a website does not support it, Majestic asks first and warns you what others on the network could see or change. Devices on your home network open as before.
- **Revoked certificates are refused.** When a certificate is stolen or issued by mistake, its issuer revokes it. Majestic downloads Mozilla's [CRLite](https://github.com/mozilla/crlite) list of revoked certificates and checks every connection against it on your computer, so nobody learns which websites you visit. A revoked certificate cannot be bypassed.
- **Clean links.** Tracking parameters such as `utm_source`, `gclid` and `fbclid` are removed from addresses before the request leaves your computer, using a list from uBlock Origin. *Kopiuj adres linku* in the page menu removes the most common ones too. If a website needs them, turn the shield off for it.
- **Global Privacy Control**, on by default. Websites are told not to sell or share your data. In some places, such as California, they must respect it.
- **Encrypted DNS** with Cloudflare or Quad9, off by default. Your internet provider no longer sees the names you look up, but the chosen company does. Names from your home network still go to Windows.
- **Cookie cleaning** on demand or after closing the browser, with a list of websites to keep signed in. It also removes localStorage, IndexedDB, website files, service workers and the page cache.

### What it does not protect against

Security claims are only useful with their limits:

- **A program with administrator rights can do anything**, including bypassing the guard. Keep User Account Control turned on.
- A program on your account can still watch the screen or click inside the Majestic window.
- The **portable version has no guard**. Another program on your account could ask Windows and the TPM to unlock the profile key.
- History, bookmarks, the list of open tabs, the page cache and files that websites store for themselves are **not** encrypted.
- The CRLite list is updated every 12 hours and does not cover every certificate issuer. A certificate the list does not know is accepted. The check also starts only after the first download, a few seconds after the first start.
- Clean links covers the page address and the data a page loads in the background, but not images and scripts, and only parameters on the list.
- HTTPS-only mode does not cover addresses written as numbers, such as `http://203.0.113.5`. They open with a warning icon.
- With encrypted DNS your internet provider can still see which servers you connect to, and usually their names.
- Cleaning after closing happens at the next start, before the first page opens. Until then the data stays on the disk, encrypted as described above, except for website files and the page cache.
- Clearing the TPM makes saved sessions unreadable. Reinstalling Windows makes both sessions and the vault unreadable, so keep a Google Drive backup of your passwords.

## Download

Get the latest version from [Releases](https://github.com/Atimaniac/majestic/releases).

| | Installer (recommended) | Portable ZIP |
|---|---|---|
| Encrypted sessions, TPM, PIN vault, device-bound sessions | yes | yes |
| Guard service | **yes** | no |
| Administrator rights | during installation | not needed |
| Data location | `%LOCALAPPDATA%\Majestic` | `dane` folder next to the program |

You need 64-bit Windows 11 and a processor with SSE4.2. Majestic is not code-signed, so Windows may show a warning. Compare the SHA-256 value given with the release. The first page after installation can take up to a minute to load.

**Portable:** unpack to a short path such as `C:\Majestic` and run `Majestic.exe`. You can move the folder with your bookmarks, history and settings. The vault, Google connection and sessions are tied to the Windows account and computer, so on another machine you start with an empty vault and sign in again. Passwords can be moved with the Google Drive backup. Removing `portable.txt` switches the program to the data in your Windows profile.

**Once the installed version has used your data, only it can open that data.** Older and portable versions cannot. The guard's keys stay in the registry (`HKLM\SOFTWARE\Majestic`) after uninstalling, because without them the vault could not be opened after a reinstall.

## Everyday features

- **Bookmarks bar** with folders, search, and import from Edge or an HTML file exported by any browser.
- **Password import from Edge:** export passwords to CSV at `edge://settings/autofill/passwords`, open the vault (padlock) and choose *Importuj z Edge*. Then click *Usuń plik CSV z jawnymi hasłami* to delete the unencrypted file.
- **Rendered by Direct3D 12**, both the pages and the browser window. Without a graphics card the processor draws them.
- **Find on page** with a match counter and highlighting.
- **Search shortcuts:** `!yt cats` in the address bar searches YouTube directly, whichever search engine you use. Type `!` to see them all: YouTube, Wikipedia, Maps, Translate, images, Allegro, GitHub, Reddit, Steam and search engines.
- **Pinned and muted tabs** from the menu under the right mouse button. A pinned tab stays on the left, comes back after a restart, does not go to sleep, and closes only from that menu.
- **Private tabs**, sleeping tabs (after a set time, or only when the computer is short of memory), downloads, history and themes.
- **Recovery:** an engine crash does not close the browser. If the graphics driver closes Majestic, it comes back with your tabs.

| Shortcut | Action | Shortcut | Action |
|---|---|---|---|
| Ctrl+T | New tab | Ctrl+L | Address bar |
| Ctrl+Shift+N | Private tab | Ctrl+D | Bookmark page |
| Ctrl+W | Close tab | Ctrl+Shift+O | Bookmarks |
| Ctrl+Shift+T | Reopen tab | Ctrl+Shift+B | Bookmarks bar |
| Ctrl+Tab | Next tab | Ctrl+H | History |
| Ctrl+1..9 | Go to tab | Ctrl+J | Downloads |
| F5 | Reload | F11 | Full screen |
| Ctrl+F | Find on page | F3, Shift+F3 | Next, previous match |
| Ctrl+M | Mute tab | Ctrl + / - / 0 | Zoom in, out, reset |

### Google Drive backup

You need your own Google client, set up once:

1. At https://console.cloud.google.com create a project and enable the **Google Drive API**.
2. In **Google Auth Platform** set the app as external and add your address as a test user.
3. Create an OAuth client of type **Desktop app** and download its JSON file.
4. In Majestic open *Konto Majestic*, create a profile, choose *Wskaż plik JSON*, then *Połącz z Google*.

In testing mode Google expires access after 7 days, and you need to connect again.

## How it works

```
majestic-straznik.exe   guard service (SYSTEM), installer version only
  Majestic.exe          window, vault, bookmarks (Rust + Slint)
    majestic-silnik.exe bridge to the engine (Rust)
      ladybird-*.exe    network, rendering, GPU and media in separate processes
```

All Majestic code is Rust, with the interface described in Slint. Ladybird (tag 2026.52.1) is a separate project in C++ and Rust, used with the patch in `silnik/ladybird.patch`.

## Building

1. Get the Ladybird 2026.52.1 sources, apply the patch (`git apply <majestic>/silnik/ladybird.patch`) and build the `ladybird-*` targets following its instructions. For packages configure it with `-DLADYBIRD_BASELINE_CPU_TARGET=ON`, otherwise the engine only runs on the same type of processor.
2. Run `cargo build --release`.
3. Replace the stock `sqlite3.dll` with one built from [SQLite3 Multiple Ciphers](https://github.com/utelle/SQLite3MultipleCiphers) 2.8.0. The engine cannot open the profile without it:

```
clang-cl /O2 /MD "-DSQLITE_API=__declspec(dllexport)" -DSQLITE_ENABLE_UNLOCK_NOTIFY=1 -DSQLITE_ENABLE_COLUMN_METADATA=1 sqlite3mc_amalgamation.c /LD /Fe:sqlite3.dll
```

4. Put the engine next to `Majestic.exe`:

```
cargo run --manifest-path narzedzia/Cargo.toml -- zbierz <Ladybird Build/release> <program folder>/silnik
cargo run --manifest-path narzedzia/Cargo.toml -- silnik <Ladybird sources> <program folder>/silnik
```

5. Packages: the `portable` command of the same tool makes the ZIP. The `program` command prepares a folder for the installer, built with Inno Setup 6.3 or later: `ISCC /DFolder=<that folder> instalator.iss`. Run the tool without arguments for help.

The Ladybird libraries used by the bridge need Python at build time (`LADYBIRD_PYTHON` selects which one). `silnik/protokol.txt` guards compatibility: if a new Ladybird version changes a message Majestic uses, the build stops and names it.

Keep paths short, because Windows cuts them at 260 characters. For development, `MAJESTIC_DATA` selects another data folder, `MAJESTIC_SILNIK_EXE` another bridge and `MAJESTIC_LOG` an engine log file. The guard ignores these when the user sets them.

## Component licences

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

Slint (GPL-3.0 or the Royalty-free licence with attribution), Ladybird (BSD-2-Clause, see `silnik/LICENCJA-Ladybird.txt`), SQLite3 Multiple Ciphers (MIT, see `silnik/LICENCJA-SQLite3MC.txt`), adblock-rust (MPL-2.0), and the EasyList, uBlock Origin, Brave and Polish filter lists (downloaded at run time, each under its own licence).
