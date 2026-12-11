# Folio

## Visual changes to the app

Prototype first. For any change to what the app shows or how people interact with it (`app/src/`),
build a clickable HTML prototype as an Artifact before editing app code. Style it with the tokens in
`app/src/theme.css`, fill it with realistic example content, and get the user's sign-off on the flow.
Then implement what was agreed.

## Browser support

The UI runs in the operating system's webview, not a browser: WKWebView on macOS, WebView2 on
Windows, WebKitGTK on Linux. Build on web features that Safari 17 supports. Put anything newer
behind feature detection with a plain fallback, without polyfills.
