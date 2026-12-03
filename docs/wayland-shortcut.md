# A shortcut for Navaja on Wayland

In a Wayland session, Navaja registers no global shortcut. Wayland lets no app read keys pressed in another app's window, and the XDG GlobalShortcuts portal, the way an app asks for one, comes after v1 ([ADR 0001](adr/0001-stack.md), "Global shortcut").

Your desktop can bind the keys for you instead. Give it a custom shortcut that runs `navaja --toggle`:

- **Navaja is running:** the command hands itself to the running Navaja and exits. Navaja hides its window if the window is shown and focused, and otherwise shows it. A window that is shown but not focused never hides on a press.
- **Navaja is not running:** the command starts it, and the window shows once it is ready.

There is never a second Navaja.

## 1. Find the command

- **deb or rpm:** `navaja --toggle`.
- **AppImage:** the AppImage's full path, then `--toggle`, for example `/home/you/Applications/Navaja_1.0.0_amd64.AppImage --toggle`. The desktop runs the command without a shell, so `~` and `$HOME` are not expanded: write the path out. Put it in double quotes if it has a space.

Try it in a terminal first, with Navaja running: the window must show, or hide if it was shown and focused.

## 2. Bind it

Pick keys the desktop does not use yet, such as Super+Shift+N. If the desktop says they are taken, pick others.

### GNOME

1. Open **Settings**, then **Keyboard**.
2. Under **Keyboard Shortcuts**, choose **View and Customize Shortcuts**, then **Custom Shortcuts** at the end of the list.
3. Choose **Add Shortcut**, or the **+** button if you already have custom shortcuts.
4. In **Name**, enter `Navaja`. In **Command**, enter the command from step 1.
5. Choose **Set Shortcut…** and press the keys, then choose **Add**.

### KDE Plasma 6

1. Open **System Settings**, then **Keyboard** > **Shortcuts**.
2. Choose **Add New** at the bottom of the list, then **Command or Script…**.
3. In **Command**, enter the command from step 1. In **Name**, enter `Navaja`. Choose **Add**.
4. With the new entry selected, choose **Add custom shortcut** and press the keys.
5. Choose **Apply**.

## If it does not work

- **Nothing happens.** Run the command from step 1 in a terminal. If it works there, give the shortcut the full path instead: for a deb or rpm, `command -v navaja` prints it.
- **The window shows but does not take keyboard focus.** On Wayland the desktop decides. GNOME and KDE let a window take focus only with an activation token, which the desktop may or may not give a shortcut's command (roadmap M2b, item 8). Click the window, then press the keys again to hide it.
- **The shortcut hides Navaja when you wanted it shown.** `--toggle` hides a window that is shown and focused. Use `navaja --show` instead if the shortcut should only ever show it.

## Other systems

On Windows, macOS and X11, record Navaja's own global shortcut in Settings instead. In a Wayland session, Settings shows the `navaja --toggle` command to bind. The steps above also work in a GNOME or Plasma X11 session.
