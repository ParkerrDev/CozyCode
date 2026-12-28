# CozyCode website

[Website](https://cozycode.netlify.app/) · [Installation](https://cozycode.netlify.app/docs.html)

Publish only the static `website/` directory. Fonts, images, scripts and video are local to that directory. The host reads the security policy in `_headers`.

## Recording the demo

Run `bin/record-demo` from the repository root with Rust, the desktop dependencies and FFmpeg with libx264. The [recording test](../desktop/src/drafts/demo.rs) renders the Rune desktop offscreen with a sample conversation. It types the first prompt, saves it, types a second prompt and restores the first. It verifies both the new draft and the empty stash before export. The script writes `website/demo.mp4` and `website/images/stash.png`.

## Checking the site

Use Node and Playwright with Chromium. Set `CHROMIUM` to a system browser executable if needed. Run `bin/check-brand` to check four window widths, the deployed security policy, image loading, keyboard controls, playback and both setup pages. Set `SCREENSHOTS` to an existing temporary folder to capture the layouts and the social image. Review `social.png` before copying it to `website/images/cozycode.png`.
