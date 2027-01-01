# Privacy

Ctrl-Alt-Kit works on your computer. It has no account, no advertising and no usage statistics.

It connects to the internet only for these things:

| When | Where | What is sent |
|---|---|---|
| At most once a day, and when you open *Settings > About*, to see whether there is a new version. Turn the daily check off in *Settings > About* | api.github.com | A plain request |
| When you press *Update now* | github.com | A plain request for the new version |
| When you download a component in *Settings > Components*, *Settings > Typing* or a tool | The address shown there (GitHub, Codeberg, Hugging Face, PyPI, NuGet) | A plain request for the file |
| When you click a photo's place on the map | openstreetmap.org, in your browser | The coordinates of that place |
| When you use *Google Drive*, *Zalo* or *Telegram* | Those programs or folders on your computer | The files you chose |

As with any download, those servers see your IP address. Their own privacy rules apply.

If you use *Settings > Keyboard* or *Settings > Typing*, the background program sees every key you press, as it must to change one. It compares each key with your list, or
turns it into your language, and passes it on. It keeps no record of what you type and sends nothing. The keys, shortcuts and texts you set up are stored in `Keys.json` on your computer, not
encrypted, so do not put passwords there.

The typing tool stores two things in the same place: whether it was on or off in each program, and, for Japanese and Chinese, the words you picked from the list
instead of its first suggestion, so they come first next time (`Typing-*.txt`). Delete those files to forget them.

Your settings, the tools you use most and unfinished work stay in `%LOCALAPPDATA%\FileConverterRust`, or next to the program in the portable version.
