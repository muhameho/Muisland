// Disposable real Electron Views menu; never loads a user's provider profile.
const { app, BrowserWindow, Tray, Menu, nativeImage } = require('electron');
app.setPath('userData', process.env.MUISLAND_TRAY_FIXTURE_DIR);
app.disableHardwareAcceleration();
let tray;
let window;
let quitSelected = false;
app.on('before-quit', () => { if (!quitSelected) app.exit(8); });
app.whenReady().then(() => {
  window = new BrowserWindow({ width: 260, height: 120, title: 'MuIsland disposable tray test' });
  const image = nativeImage.createFromBitmap(Buffer.alloc(16 * 16 * 4, 255), { width: 16, height: 16 });
  // Like packaged Codex, use a GUID and build the popup on right-click.
  tray = new Tray(image, '2bca91d2-7fa6-4d73-ae47-5e9e22fc4237');
  tray.setToolTip('MuIsland disposable tray test');
  const menu = Menu.buildFromTemplate([
    { label: 'Show App', click: () => app.exit(9) },
    { label: 'Sign out', click: () => app.exit(7) },
    { type: 'separator' },
    { label: 'Exit', enabled: false },
    { label: 'Quit Codex', click: () => { quitSelected = true; app.quit(); } },
  ]);
  menu.on('menu-will-show', () => console.log('menu shown'));
  tray.on('right-click', () => {
    // Console-launched tests can lack foreground rights. In that case host
    // the same Chromium menu on the test window after the real tray callback.
    console.log('tray callback focused=' + window.isFocused());
    menu.popup({ window });
  });
  window.loadURL('data:text/html,<title>MuIsland tray test</title>').then(() => {
    window.show();
    console.log('ELECTRON_TRAY_READY');
  });
});
