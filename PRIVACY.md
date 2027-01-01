# Privacy

Ctrl-Alt-Kit works on your computer. It has no account, no advertising and no usage statistics.

It connects to the internet only for these things:

| When | Where | What is sent |
|---|---|---|
| At most once a day, to see whether there is a new version. Turn it off in *Settings > Application* | api.github.com | A plain request |
| When you press *Update now* | github.com | A plain request for the new version |
| When you download a component in *Settings > Components* | The address shown there (GitHub, Hugging Face, PyPI, NuGet) | A plain request for the file |
| When you click a photo's place on the map | openstreetmap.org, in your browser | The coordinates of that place |
| When you use *Google Drive*, *Zalo* or *Telegram* | Those programs or folders on your computer | The files you chose |

As with any download, those servers see your IP address. Their own privacy rules apply.

Your settings, the tools you use most and unfinished work stay in `%LOCALAPPDATA%\FileConverterRust`, or next to the program in the portable version.
