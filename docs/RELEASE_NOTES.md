VerseVision turns sermon notes into Bible verse and sermon-point slides for ProPresenter.

## What's new in 1.2.1

- **Wording.** After you pick a mode, the drop box now says "or click to pick files" (it said "a file"), and an empty result says "No slides found in these files".

## What's new in 1.2.0

- **Pictures and videos.** Drop pictures (PNG, JPEG, GIF, BMP, TIFF) and videos (MP4, MOV, M4V) on the page, alone or with your notes, as separate files, a folder or a zip. Each becomes a slide. With notes, VerseVision suggests where each one goes among the verses and points from its file name, marks every suggestion "Guessed" in the review, and lets you move, reorder or leave out any of them before you import. Details: `docs/graphics.md` in the source.
- **MOV becomes MP4.** ProPresenter opens MOV files but does not play them well, so VerseVision converts them first. Most (H.264 or HEVC video with AAC sound) are only re-wrapped, so the picture and sound are untouched and nothing needs installing. Others (ProRes, for example) are re-encoded with `ffmpeg`, or with the Mac's own `avconvert`, when one is available; otherwise the file is listed as left out, with the reason.
- **Safe with what you drop.** Pictures cut off by a stopped download, empty or fake files, unsafe names, zip bombs and files over the limits (512 MB each, 1 GB and 400 files per drop) are listed as left out and never imported. Files already in ProPresenter's media folder are never overwritten, and Undo removes only the copies an import made.
- **The drop box answers in place.** While you drag files over the page, the "Drop your notes here" box itself turns blue and says "Drop to import", or amber with the reason when something is missing (a Bible key, or a presentation to add to).
- **Honest about playlists.** When ProPresenter will not add a new presentation to a playlist, because it has not opened the new file yet, the page says so and tells you what to do.

Unpack your download and follow the bundled `START-HERE.txt`. These builds are unsigned. `SHA256SUMS` lets you verify the downloaded archive.
