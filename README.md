# Breeze

Breeze is a small bar at the top of your screen. Say or type what you want, and it does it in your apps with its own cursor, or draws on the screen to show you how. It works with any model you have an API key for, including custom endpoints.

![Breeze fills in a form: its cursor glides to each field and button, with its face flying beside it](docs/breeze-at-work.gif)

It behaves like OpenAI's Skydive, but runs on Windows, with your own key. It is an independent project: the code, name and artwork are its own, and it isn't affiliated with OpenAI or any model provider.

## Start

1. Download [Breeze-setup.exe](https://github.com/abdurrhmanmoustafa-eng/breeze/releases/latest/download/Breeze-setup.exe) and run it. You need Windows 10 or 11, 64-bit. The settings open the first time.
2. Choose **Custom** (or a service), paste the address and your key, and press **Connect**. Breeze reads the model list from the endpoint. If it has none, add models by name, such as `claude-fable-5-2` or `gpt-6.3-astra`.
3. Press **Test** next to a model. This checks that it answers, sees pictures and clicks where it should. **Speed test** below the list lets it fill in a practice form and shows how fast it is.
4. Press **Ctrl+Space** anywhere and tell Breeze what to do. You can change the shortcut in the settings (some code editors use Ctrl+Space too).

Windows may warn about an unknown publisher, because the installer has no paid Windows certificate. Choose **More info**, then **Run anyway** if you trust it.

## Use

| You want to | Do this |
|---|---|
| Open or close the bar | The shortcut, or the icon near the clock |
| Switch model or thinking | The model name in the bar |
| Talk | The microphone in the bar |
| Change course while it works | Just say or type it |
| Stop | **Stop**, say "stop", or press Esc twice |
| Pause | Use your mouse or keyboard. Breeze lets go at once and carries on when you stop |
| Remove a drawing | Point at it and press its X, or say "clear" |
| Be shown instead of helped | "Show me how to…" |
| Move the bar | Drag its face to the left, middle or right |
| Change its colour | **Settings, Look**: 12 colours for Breeze, its cursor, its drawings and its icon |
| Have it ready after a restart | **Settings, Behaviour, Start with Windows** |

While it works, Breeze's cursor travels to everything it clicks or fills in, its face flies beside it, and a small label says what it types or which keys it presses. When it is done, or has a question, the face goes back to the bar.

The colour of the icon changes in the window, in the taskbar, near the clock and on Breeze's shortcuts. The icon of the program file itself stays as it is, because Windows reads it from inside the file.

Things to try: "open Notepad and write a shopping list for pancakes", "show me how to change my wallpaper", "circle the cheapest one", "make the captions bigger and yellow", "remember that I use Edge for work".

## Voice

Choose who listens under **Settings, Voice**:

- **Windows** shows words as you say them. It needs *Online speech recognition* switched on in Windows settings (Privacy & security, Speech), and Microsoft's service does the work.
- **My endpoint** sends each sentence to `/audio/transcriptions` on an endpoint you choose.
- **Live voice** is a voice model that talks with you: GPT-Live (such as `gpt-live-1.2`) or Gemini Live (such as `gemini-live-1`). You can interrupt it. It hands the work to the model you picked, and never sees your screen. When Breeze needs a yes, only your own words count. An endpoint for GPT-Live must offer `/live/sessions`; Gemini Live needs Google's own address.

## Costs

The bar shows what today has cost so far. **Settings, Costs** has the month, the split by model and a spending limit for each day or month: Breeze stops when it is reached. These are estimates from the tokens your endpoint reports and list prices of 24 December 2026. If your endpoint charges something else, type in its prices.

## Updates

Breeze looks on GitHub for a new version when it starts and every 6 hours, fetches it, and puts it in place while nobody is using the PC. It takes a few seconds, and Breeze is back near the clock afterwards. Your settings and keys stay.

**Settings, About** shows where an update is, has a button to look or restart right away, and lets you switch this off. Breeze accepts only installers signed with the project's own key.

## Safety and privacy

- While it works on a request, Breeze sends pictures of your screen, the names of the controls in the front window and your words to the endpoint you picked. Between requests it looks at nothing.
- To find new versions Breeze asks GitHub, which sees your internet address like any website does. Nothing else about you goes there.
- Your key is kept in Windows Credential Manager, not in a file.
- Windows of common password managers, and of the apps you list under **Settings, Privacy**, are blacked out before a picture is sent. Breeze doesn't read, click or type in them.
- Breeze asks before it sends, posts, buys, deletes or installs something, and never types into password fields or types card numbers. The checks go by the names of buttons and by what the model says it is doing, so they can miss something. Keep an eye on important work.
- Text on a web page can try to give the model orders. It is told to ignore them, but no model does so every time.
- Breeze can't control windows that run as administrator.

## Build it

You need Rust 1.88 or later with the MSVC tools, and Node 22 or later. Use a short folder path: Windows build tools fail on very long ones.

```powershell
npm install
npm run tauri build
```

The program is then in `target\release`, and its installer in `target\release\bundle\nsis`. `npm run tauri dev` starts it with live reload.

```powershell
cargo test -p breeze-core
```

runs the tests of the engine against a stand-in endpoint. `scripts\release.ps1` builds, signs and publishes a version; the start of that file says how. A copy you publish yourself needs your own key and address under `plugins.updater` in `src-tauri/tauri.conf.json`, and your own address in `src-tauri/src/update.rs`. `crates/core/examples/drive.rs` tries the engine on the real desktop in a small window of its own.

| Folder | What it holds |
|---|---|
| `crates/core` | The engine: screen, hands, model formats, tasks, voice, safety checks |
| `src-tauri` | The Windows app around it: windows, tray, shortcut |
| `src` | The bar, overlay and settings |
| `vendor/freefall` | Parts of Freefall (MIT). One change: `windows/src/win/ax.rs` also reads web pages inside other apps |

For testing, `BREEZE_DATA_DIR` moves the settings file, `BREEZE_KEY_SPACE` keeps test keys apart and lets a test copy run beside yours without updates, and `BREEZE_VISIBLE_TO_CAPTURE=1` lets screenshots show Breeze. `--quiet` starts it in the tray, `--practice` opens only the speed test's form.

## Licence

[MIT](LICENSE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the code Breeze builds on, and [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt) for the packages inside it. `node scripts/licences.mjs` writes that file anew.
