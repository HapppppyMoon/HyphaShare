<div align="center">

<img src="docs/icon.png" width="120" alt="HyphaShare icon">

# HyphaShare

**A software KVM switch: one keyboard, mouse and clipboard for all your computers, over the network**

No cables, no switch box. Push the cursor off a monitor edge and you are typing on the next computer.

[![build](https://github.com/HapppppyMoon/HyphaShare/actions/workflows/build.yml/badge.svg)](https://github.com/HapppppyMoon/HyphaShare/actions/workflows/build.yml)
![Ubuntu](https://img.shields.io/badge/Ubuntu-X11-E95420?logo=ubuntu&logoColor=white)
![Windows](https://img.shields.io/badge/Windows-x64%20%7C%20ARM64-0078D4?logo=windows&logoColor=white)
![macOS](https://img.shields.io/badge/macOS-11%2B-000000?logo=apple&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-GPL--3.0-3bb273)

**English** · [한국어](README.ko.md)

</div>

---

> 🍄 Hyphae are the threads of a fungus. Underground, they link separate trees and pass nutrients between them.
> HyphaShare does the same for your devices: the cursor, keystrokes, text, images and files flow between them as if they were one machine.

<div align="center">
<img src="docs/layout.svg" width="720" alt="Laptop 2 is reached by going up from Monitor 2 and left from Monitor 3; Laptop 1 sits below Monitor 2 and Monitor 1">
</div>

## ✨ Why HyphaShare?

Barrier and Deskflow treat each computer as **one rectangle attached on one side**. Real desks don't look like that.

|  | Barrier / Deskflow | **HyphaShare** |
|---|---|---|
| Where a laptop can sit | One side of the whole computer | **Next to any edge of any monitor** |
| Ultrawide or mixed resolutions | Edges must line up | **Size and slide the boxes to choose which part of each edge crosses and which part is a wall** |
| PrintScreen, Hangul/Hanja keys | Often break across operating systems | **Sent by physical key position** |
| Clipboard | Garbled text, no images | **UTF-8 text, PNG images, files of any size** |

## 🚀 Features

- 🖱️ **Keyboard & mouse**: any device can drive any other, including wheel and side buttons
- 🗺️ **Per-monitor layout**: drag every monitor of every device into place; the cursor crosses only where the boxes touch, just like monitors on your desk
- 📋 **Clipboard**: text, images, files and folders of any size with ordinary copy and paste. Files travel only when you paste them into a file manager; pasted anywhere else you get their location as text
- 🔐 **Secure**: pair once with a 6-digit code; every connection is encrypted with the Noise protocol
- 📡 **Zero config**: devices on the same network find each other
- 🔀 **Many devices at once**: one PC can share with several devices at the same time
- 🎚️ **Sharing follows the layout**: a device is shared while its box touches another device's box. Presenting on a laptop? Drag its box away
- 💻 **Dual boot**: drop one system's box onto the middle of the other's, and both systems of one laptop use the same spot
- 📜 **Clipboard history**: press Win+V (Windows) or Super+V (Ubuntu) to search and paste anything you copied on any device, in a window that opens right next to the mouse, images included
- 🌐 **Korean & English**: the UI follows your system language
- ⌨️ **Key mapping**: choose which key sends which, per device. Between a Mac and other systems, Command and Ctrl line up on their own and Caps Lock switches Korean/English like on the Mac
- 🔔 **New version notice**: checks GitHub for a new release at start and every 6 hours, and tells you with a small window
- 🆓 **Free and open source** (GPL-3.0)

## 📦 Install

| Platform | Package |
|---|---|
| 🐧 Ubuntu (X11, x64) | [**hyphashare_amd64.deb**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/hyphashare_amd64.deb) (open with Software Install, or `sudo apt install ./hyphashare_amd64.deb`) |
| 🪟 Windows 10/11 x64 | [**HyphaShare-Setup-x64.exe**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-Setup-x64.exe) |
| 🪟 Windows 10/11 ARM64 | [**HyphaShare-Setup-arm64.exe**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-Setup-arm64.exe) |
| 🍎 macOS 11+ (Apple silicon & Intel) | [**HyphaShare-macOS.zip**](https://github.com/HapppppyMoon/HyphaShare/releases/latest/download/HyphaShare-macOS.zip) (unzip, then move HyphaShare to Applications) |

Click a file to download the latest version. Older versions are on the [**Releases**](https://github.com/HapppppyMoon/HyphaShare/releases) page.
Every installer sets HyphaShare to start at login. The Windows one also adds a firewall rule.

> [!NOTE]
> The installers are not code-signed, so Windows and macOS may warn before running them.
> - **"Windows protected your PC"** (SmartScreen): click **More info**, then **Run anyway**.
> - **Download blocked in the browser**: open the download list, then choose **Keep** (Edge: **⋯ → Keep → Show more → Keep anyway**).
> - **macOS says the developer cannot be verified**: right-click HyphaShare and choose **Open**. On first run, turn HyphaShare on under **System Settings → Privacy & Security → Accessibility** and **Input Monitoring**, then start it again.
> - **Smart App Control blocks it with no Run button**: right-click the file → **Properties** → tick **Unblock** → **OK**, then run it again. If it is still blocked, Smart App Control has to be turned off in **Windows Security → App & browser control**.

## 🏁 Quick start

1. Run HyphaShare on every device, then choose **Open layout & devices** from the tray icon
2. Drag a nearby device from the top left of the layout next to a monitor, then type the 6-digit code shown on the other device
3. Drag the monitor boxes to match your desk
4. Push the cursor off the edge 🎉

> [!WARNING]
> Quit Barrier, ClipCascade and similar tools first. They grab the same input and clipboard.

> [!TIP]
> If the cursor ever gets stuck, press **Ctrl+Alt+Shift+Esc** (Control+Option+Shift+Esc on a Mac) on the keyboard in your hands. The cursor comes back and every device reconnects. You can change the keys on the settings page.

## 🔗 Works with Tailscale

Devices on the same [Tailscale](https://tailscale.com) network show up as nearby devices even on different Wi-Fi networks. No addresses to type: drag one next to a monitor and enter the code, just like on your home network.

- If two devices also share a local network, HyphaShare connects over it first
- Nothing to set up: Tailscale only needs to be installed and signed in on each device

<sub>Tailscale is a trademark of Tailscale Inc. HyphaShare is an independent project, not affiliated with Tailscale.</sub>

## 🔒 Windows service mode

Normally Windows does not let a program control the lock screen, UAC prompts or windows of programs run as administrator. Tick **Run as a Windows service** in the Windows installer to have the cursor and keyboard work there too.

- HyphaShare then starts with Windows, before anyone signs in, so you can also unlock this PC from another device
- It runs under the SYSTEM account, so pairings are carried over once on install, and the tray menu has no **Start at login** or **Quit**
- To turn it off, run the installer again without the box ticked

## 🛠️ Build from source

```sh
cargo test
cargo deb                                       # Ubuntu .deb
cargo check --target aarch64-pc-windows-msvc    # Windows compile check from Linux
```

<details>
<summary><b>Ports and files</b></summary>

| | |
|---|---|
| TCP 47821 | Encrypted sessions |
| UDP 47820 | Discovery broadcast |
| 127.0.0.1:47822 | Settings page (local only, token protected) |
| Settings and keys | `~/.config/hyphashare/` · `%APPDATA%\hyphashare\` |
| Log | `~/.cache/hyphashare/log.txt` · `%LOCALAPPDATA%\hyphashare\log.txt` |

</details>

## 🗺️ Roadmap

- [x] Per-monitor edges, keyboard & mouse, clipboard (text, images, files)
- [x] Ubuntu (X11), Windows x64 / ARM64
- [x] Devices on other networks (Tailscale)
- [x] Windows service mode: control the lock screen and admin windows
- [ ] macOS (testing)
- [ ] Android
- [ ] Wayland

## 📄 License

[GPL-3.0](LICENSE)
