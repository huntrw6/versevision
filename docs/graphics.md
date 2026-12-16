# Pictures and videos

Drop pictures and videos on the VerseVision page together with your sermon notes, or by themselves. Each one becomes a slide.

## What you can drop

- Notes: PDF, Word (`.docx`), text, Markdown or HTML. One notes file per import.
- Pictures: PNG, JPEG, GIF, BMP, TIFF.
- Videos: MP4, MOV (becomes an MP4), M4V.
- Any mix of these as separate files, a folder, or a zip file (a zip may hold folders and a zip may hold a zip, two levels deep).

A QuickTime movie (`.mov`, or any movie that is QuickTime inside) is made into an MP4 before it goes to ProPresenter, which opens `.mov`
files but does not play them well. Most are H.264 or HEVC video with AAC sound, and those are only *re-wrapped*: the picture and sound are
byte for byte the same, it takes a moment, and nothing has to be installed. The review says "Converted from MOV to MP4" on each one, and
names what was left behind (a timecode track, say). A movie that cannot be re-wrapped (ProRes, uncompressed sound, a fragmented movie) is
re-encoded to H.264 and AAC when the computer has `ffmpeg`, or, on a Mac, its own `avconvert`; that takes a while and the page says so.
Without either, the movie is listed as left out, with the reason.

Anything else is listed in the review as left out, with the reason (for example, a WebP picture: save it as PNG or JPEG first). Computer
clutter such as `.DS_Store` and `__MACOSX` is ignored without a message. A file counts by what it holds, not by its name: a web page named
`photo.png` is refused.

A picture that ends too early (a download that stopped half way) is left out as damaged.

Limits: 512 MB for one picture or video, 1 GB and 400 files for one drop, 25 MB for the notes. The page checks the sizes before sending.

## Where they go

- **New** with no notes: a new presentation holding one slide per picture or video, named after the folder or zip (or the one file). When
  you picked a playlist in the sidebar, the new presentation is added to the end of that playlist.
- **Append** to a presentation you picked: the new slides go at the end, the same way verse and point slides do. VerseVision writes a new
  file and keeps the playlist working, as it does for notes, and a backup of the original is kept.
- **Notes and pictures together**: the pictures go among the verses and points. VerseVision reads only the file names: a name that says
  `point 3`, `intro` or `closing`, or that shares words with a verse or point, gets a suggested place and the reason. Every suggestion is
  marked "Guessed" in the review, and each picture has a menu to put it at the start, after any verse or point, or at the end. Order
  within one place follows the list; the arrows move a picture up or down. Untick a picture to leave it out.

## What happens in ProPresenter

ProPresenter's network API cannot add media, so VerseVision does what ProPresenter itself does: it copies each file into
`ProPresenter/Media/Assets` (beside `Libraries`) and writes a presentation whose slides point at those copies. ProPresenter lists the new
file at once, without restarting.

- A file already in `Media/Assets` with the same bytes is reused. A different file with the same name gets a number (`Photo 2.jpg`).
  Nothing is overwritten.
- If an import fails, the copies it made are taken out again.
- **Undo** in History removes the presentation (or the added slides) and the copies that import made, unless a later import still shows
  the same file, or you changed the copy.
