# Windolive page reader (Chrome and Edge extension)

Lets the Windolive app on the same computer read the buttons and fields of the
page in front from inside the browser, and fill or press them when the person
asks. Without it Windolive reads pages from outside through UI Automation,
which keeps working exactly as before.

## What it does, and what it does not

- `background.js` holds one connection to the Windolive app, through Chrome's
  native messaging. Chrome starts only the program the Windolive installer
  registered (`windolive-page-bridge.exe`), and that program answers only this
  extension.
- `page.js` is run in the tab in front only when the app asks. It lists the
  controls a person can see and use (never a password box, nor its text) and
  fills or presses one by the number the last read gave.
- Nothing is sent to any server: the bridge connects only to the loopback
  address the app wrote to a file in the user's own data folder. Nothing is
  stored. It does not run in incognito windows.

## Load it by hand (until it is in the Chrome Web Store)

1. Install Windolive and start it.
2. Open `chrome://extensions` (Edge: `edge://extensions`) and turn on
   Developer mode.
3. Press "Load unpacked" and pick `C:\Program Files\Windolive\browser\extension`.

That installed copy carries the public key of `id.pub.pem` in its manifest, so
its id is `haafabecnnkbecdkjgloddhlodjhjadi` on every computer: the id the
bridge lets in. The `manifest.json` here carries no key (the store gives an
item its own), so this folder loaded as it is gets another id and is not
answered; the tests load a copy with the key added.

It connects to the app within half a minute.

## Publishing to the Chrome Web Store (the owner's steps)

1. Register a developer account at <https://chrome.google.com/webstore/devconsole>
   (a one-time fee, paid to Google).
2. Zip the three files `manifest.json`, `background.js`, `page.js` and upload
   the zip as a new item.
3. In the listing, say what each permission is for:
   - `nativeMessaging`: to talk to the Windolive app installed on the same computer.
   - `scripting` and access to all sites: to read and fill the page in front
     when the user asks Windolive to do something on it; the user can be on any site.
   - `alarms`: to look for the app again after it was closed.
   - Data use: page content is passed to the app on the same computer and
     nowhere else; nothing is collected, sold or stored.
4. The store shows the item's id as soon as the zip is uploaded. Add `chrome-extension://<that id>/` to
   `ORIGINS` in `clients/bridge/src/main.rs` and to `allowed_origins` in
   `clients/windows/packaging/com.windolive.page.json`, and release a new
   Windolive.

## Tests

- `clients/core/tests/page_server.rs`: the app's side against a scripted bridge.
- `clients/core/tests/page_browser.rs` (Linux) and
  `a_page_is_read_and_filled_from_inside_the_browser` in
  `clients/windows/tests/e2e_windows.rs` (Windows desktop): the whole path in a
  real Chrome for Testing, where `WINDOLIVE_CHROME_FOR_TESTING` names one.
