# Privacy

Ctrl-Alt-Kit works on your computer. It has no account, no advertising and no usage statistics.

It connects to the internet only for these things:

| When | Where | What is sent |
|---|---|---|
| At most once a day, and when you open *Settings > About*, to see whether there is a new version. Turn the daily check off in *Settings > About* | api.github.com | A plain request |
| When you press *Update now* | github.com | A plain request for the new version |
| When you download a component in *Settings > Components*, *Settings > Typing* or a tool | The address shown there (GitHub, Codeberg, Hugging Face, PyPI, NuGet, cgsecurity.org, openvpn.org, wireguard.com) | A plain request for the file |
| When you connect to a server in the file manager or the terminal | The server you entered | Your sign-in, and the files and commands you send |
| When you connect the VPN | The VPN server you chose | Your sign-in or key, then all your internet traffic |
| When you use Surfshark in the VPN window: the list of servers, at most twice a day, and the OpenVPN profiles | api.surfshark.com, my.surfshark.com | A plain request |
| When you click a photo's place on the map | openstreetmap.org, in your browser | The coordinates of that place |
| When you use *Google Drive*, *Zalo* or *Telegram* | Those programs or folders on your computer | The files you chose |

As with any download, those servers see your IP address. Their own privacy rules apply.

If you use *Settings > Keyboard* or *Settings > Typing*, the background program sees every key you press, as it must to change one. It compares each key with your list, or
turns it into your language, and passes it on. It keeps no record of what you type and sends nothing. The keys, shortcuts and texts you set up are stored in `Keys.json` on your computer, not
encrypted, so do not put passwords there.

The typing tool stores two things in the same place: whether it was on or off in each program, and, for Japanese and Chinese, the words you picked from the list
instead of its first suggestion, so they come first next time (`Typing-*.txt`). Delete those files to forget them.

Servers you save are stored in `Servers.json`: names, addresses, user names and passwords are encrypted with a key that Windows opens only for your account on this computer, and with your
master password if you set one. Passwords are saved only if you ask. `KnownServers.txt` lists the keys of servers you trusted, as OpenSSH does, and is not encrypted. FTP without TLS, Telnet and raw TCP send
everything, your password too, unencrypted over the network; the app says so where you choose them. Saving the output of the terminal to a file is off until you turn it on.

A file you view or edit on a server is first copied to a folder of your own (`CtrlAltKit-view` in the temporary folder, or in `~/.cache` on Linux), not encrypted. Copies you only viewed are deleted when you close the file
manager, if their viewer is closed by then. Copies you edited, and any left over, are deleted the next time the app starts a day or more after the last change.

VPN profiles and your Surfshark name, password or key are stored in `Vpn.json`, encrypted by Windows for your account. They are handed only to OpenVPN or WireGuard on this computer. While WireGuard is connected, its
settings, with the key, sit in a folder that only administrators can read, and are deleted afterwards. Your VPN provider can see what your internet provider otherwise would.

The text editor keeps unsaved text in the `Notepad` folder, not encrypted, so it can bring it back. Turn off *Remember open files and unsaved text* in its *View* menu if you do not want that.

Recovering files only reads the drive. What it finds stays in memory until you choose where to save it; the deep scan writes straight to the folder you choose.

The CSV editor keeps a copy of an unsaved table, not encrypted, until you save or discard it.

Your settings, the tools you use most and unfinished work stay in `%LOCALAPPDATA%\FileConverterRust`, or next to the program in the portable version. On Linux they are in `~/.local/share/ctrl-alt-kit`, and on a Mac
in `~/Library/Application Support/Ctrl-Alt-Kit`. There the key that opens your saved servers is kept in KWallet or GNOME Keyring, and in the macOS Keychain.
