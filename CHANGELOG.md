# Changelog

**English** · [한국어](CHANGELOG.ko.md)

## 1.3.1

### Fixed
- In the light theme the new-version notice had a black background, which hid its title (which version is out)

## 1.3.0

### New
- The clipboard history window (Win+V, Super+V) opens right next to the mouse. Without room it opens on the other side, and it stays on the monitor the mouse is on

## 1.2.4

### Fixed
- A device that was off no longer brings back a device you removed in the meantime. A removed device returns only when paired again with its 6-digit code, and devices that connect later drop it too

## 1.2.3

### Fixed
- On Windows, after handing the cursor to another device, that device's mouse or touchpad sometimes stopped working (the keyboard still typed). Every move is now measured from where the cursor really is, so a slip is corrected at once

### Changed
- Removed the automatic restart after HyphaShare stops responding for 3 seconds. Use the emergency escape keys if the cursor gets stuck

## 1.2.2

### Fixed
- Both cursors vanished when you crossed with one device's mouse and then used the other device's mouse or touchpad. Now the mouse and keyboard used last take the cursor
- On devices that reach each other both through Tailscale and the local network, the mouse froze when the connection switched paths. A working connection now keeps its path
- The log says where the cursor went and how many emergency escape keys were held

## 1.2.1

### New
- Emergency escape keys: if the cursor gets stuck, Ctrl+Alt+Shift+Esc (Control+Option+Shift+Esc on a Mac) brings it back and reconnects every device. Change the keys on the settings page
- If HyphaShare stops responding for 3 seconds, it frees the cursor and restarts itself

### Fixed
- The app could freeze when a device connected while the settings page was open
- Keys a disconnected device held down (Ctrl and the like) stayed pressed
- The update check retries a minute later when it fails right after startup
- Log lines are no longer lost when the computer is switched off hard

## 1.2.0

### New
- New version notice: checks GitHub for a new release at start and every 6 hours, and tells you with a small window and a tray menu entry

## 1.1.1

### Fixed
- The cursor crosses only where the boxes touch on the layout, never jumping to a monitor that does not touch
- Korean text in the macOS clipboard window showed as boxes
- On macOS, the menu bar icon stopped responding after the clipboard window closed

## 1.1.0

### New
- macOS support (Apple silicon and Intel)
- Key mapping: choose which key sends which, per device. Between a Mac and other systems, Command and Ctrl line up on their own and Caps Lock switches Korean/English like on the Mac

### Fixed
- Korean file names sent from a Mac showed as separate letters

## 1.0.0

- First public release: per-monitor layout, shared keyboard and mouse, shared clipboard (text, images, files), clipboard history, 6-digit pairing with encryption, devices on other networks through Tailscale, Windows service mode
