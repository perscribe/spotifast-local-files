---
title: Soloist Local Files Mod
description: Experimental mixed playlist playback in the perscribe modification.
---

This experimental modification keeps Spotify catalogue audio on Soloist and
uses a separate file decoder for local songs. In Settings, choose the folder
containing the files while keeping Soloist enabled. The folder is scanned
using the same metadata matching as built-in playback.

The selected folder appears as **Local files** in Your Library. It is an
automatically generated playlist, with title/artist/album filtering, sorting,
multi-selection, and normal song menus. Use **Refresh** after changing files,
or **Choose folder** to select another source. No music is copied or uploaded.
Right-click a song or selection and use **Add to playlist**, or drag songs to
an editable playlist in the library. Duplicate confirmation still applies.

Adding local songs requires the same-account Spotify access session (available
alongside Soloist). The mod writes their `spotify:local:` metadata through the
existing session playlist service, against a freshly read playlist revision.
A mixed selection is inserted as one ordered change, with no automatic retry.
A timeout asks you to refresh before trying again. Other computers need their
own matching music files; the library's Local files playlist itself is local.

Settings retains **Local files** with **Choose folder**, **Open folder**, and
**Remove**. Changing the directory rescans it and replaces the generated
library rows. Removing the source does not delete any music files.

Playlist edits are saved to the same Spotify account used by the official
desktop and phone apps. A local playlist entry carries metadata, not audio.
To play it on a phone, copy the matching audio file to that phone and enable
Local audio files in Spotify. See [Spotify's local-file instructions](https://support.spotify.com/article/local-files/).

This mod is compiled into Spotifast, not loaded as an extension, so an
upstream build does not contain it. Update by applying and testing
the patch against the new upstream version, then using the resulting mod
build. The provided build script pins v0.17.2 and deliberately rejects a
different source revision; it does not assume future patches are compatible.
`contrib/perscribe/update-upstream.ps1` merges a newer upstream release into
a new `update/<tag>` branch and runs the checks; see
`contrib/perscribe/README.md`.

The mod has a version line of its own, starting at 1.0.0, and its updater
follows only the mod's releases, from the repository `Cargo.toml` names.
Upstream's releases are never offered, downloaded or installed.

A copy from the mod's Windows package or portable ZIP updates itself. It asks
GitHub once a day (**Automatic update checks**). A newer release on the same
major version downloads in the background, not on a metered connection or
without internet, and installs the next time Spotifast starts, before its
window opens. **Restart to update** in the update window installs it at once.
With **Update automatically** off, for a new major version, and after going
back to an older version, the update window asks first. If the new version
can't be installed or doesn't open its window, the old one is put back and
started again. That version is then never downloaded or installed by itself
again, only from the update window. A release newer than it is automatic.

Only a release whose `checksums.txt` is signed with the mod's own Ed25519 key
installs (`checksums.txt.sig`, the raw 64-byte signature). The public half is
in `assets/update-public-key.hex`, 64 hexadecimal digits; anything else in the
file stops the build. A release that does not verify is only announced, with a
link to its page. So is any release to a copy of another kind, such as one
built from source or one put in upstream's folder: only the folder the mod's
Windows package recorded counts as installed by it. Copies from before 1.0.0
need one download by hand.

`cargo test --test update_drill` updates real copies of a stand-in from 1.0.0
to 1.0.1 with a release on your own computer, and tries what must fail.
`packaging/windows/test-msi.py` does the same with the Windows package when
`UPDATE_DRILL` names that test's program.

The Windows package installs beside an upstream Spotifast, in
`%LOCALAPPDATA%\Programs\Spotifast-local-files`, and neither updates or
removes the other. They share one set of settings and one sign-in, so only one
runs at a time. The package refuses upstream's folder. It takes `spotify:`
links only when no other program has them, and gives up only its own when
uninstalled; **Settings → Apps → Default apps** in Windows can hand them to it.
**Start with the computer** is one entry for both.

**Automatic update checks** and **Update automatically** are in the settings
the two share, so turning either off in one turns it off in both. Each still
follows only its own releases.

What only the mod knows has fields of its own in the shared files, which
upstream ignores and drops when it saves: `local_files_newest_run` in
`settings.json`, the newest version of the mod that ran here, so that neither
takes the other's version for one the person went back from, and
`artist_sorts` in `session.json`, because a sort by artist among the others
would make upstream drop the whole session. Once upstream has saved
`settings.json`, the mod no longer knows that you went back to an older
version of it, or that an update failed (`local_files_update_tried`), and tries
that update once more.

Playback reuses complete, current playlist rows already in the interface.
For a partially loaded playlist, the same-account Spotify access session can
check its URI list in pages of 1,000 without downloading every song's details.
A catalogue-only result goes straight to ordinary Soloist playback. A mixed
playlist resolves song details in one batch, retaining duplicate positions.
If the compact read has not answered after a short head start, the existing
paginated API starts alongside it. The first successful complete result is
used, and the other request is cancelled. API pages are read at most four at
a time through the existing credential budgets and rate-limit handling,
retaining playlist order, duplicate occurrences and unavailable row slots.
Incomplete or changed paging results are rejected instead of shortening the
queue. This reduces serial network waits without keeping another playlist
cache; cold playlist playback still needs a complete context read.
The folder index is shared with the library instead of rescanned per click.
Sorted or filtered mixed lists and manual queue additions carry already
loaded song and episode details with their URIs, so upcoming rows retain
their titles, artists, artwork and durations without another network read.
This includes songs queued from Home, Artist and Recent views, and episodes
queued from saved shows or search results. Existing loaded data is reused;
there is no separate queue metadata cache.
Switching between mixed playlists preserves pending manually queued songs,
repeat/shuffle choices, and the file decoder, which is still released when
returning to catalogue audio. Available local files and Spotify songs share an
occurrence-based queue, so duplicate songs retain their positions. Missing
local files are skipped unless directly selected, in which case playback
reports the missing file. Ordinary collections without local files keep the
existing Soloist route.

Changing Soloist's **Audio quality** or **Normalize volume** restarts it. A
mixed queue that was playing carries on afterwards from the same song and
place, with the songs queued by hand; a paused one stays paused, and Play
continues it. Another song, Pause, or another device chosen meanwhile wins.

The controller pauses Soloist before decoding a local file and stops the
decoder before starting catalogue audio. It uses Soloist's documented
loopback WebSocket commands. The file decoder does not authenticate to Spotify
or announce a second Connect device. No music or account data is uploaded.

While coordinating a mixed queue, Spotifast hands Soloist the playing song
followed by the Spotify songs after it, up to the next local file (at most
50), as one list over the same-account playback session. The phone and
other Spotify apps then show those songs as what plays next, and Next,
Previous, or a tapped song in them moves Spotifast's queue too. Soloist is
held in repeat-one only where it cannot carry on by itself: on the last
Spotify song before a local file, when Repeat one is chosen, and after the
queue changed since the list was handed over (a song added, removed or
reshuffled), until the next song hands over a fresh list. Without the
playback session, each song is played alone in repeat-one as before. Spotifast implements
the selected repeat and shuffle modes in its own queue and restores those
options when mixed playback ends. A handoff can have a short gap or repeat a
small part of the song's opening while the end is detected. Gapless playback
is not promised.

This is not full Spotify parity. Mixed queue persistence, full queue editing,
reconciliation of a pre-existing Soloist manual queue, and controlling local
files from another Spotify client are not implemented. Starting playback in
another client stops the local decoder. New local queue additions are enabled
while a mixed playlist is active on this computer. Search and ordinary Spotify
playback continue to use the existing application routes.

The GNU Windows build omits MilkDrop and native Soloist audio capture because
those optional features need additional native build prerequisites. The
source patch retains the upstream implementations for a full-feature build.

Opt-in hardware tests are `file_decoder_plays_seeks_pauses_and_finishes_without_connect`
and `live_soloist_and_file_handoffs`. They require
`SPOTIFAST_TEST_LOCAL_FOLDER`; the handoff test also needs
`SPOTIFAST_TEST_SOLOIST_PORT`, a logged-in owned Soloist with a selected
catalogue song, and an empty manual queue. The handoff test changes playback
temporarily and restores the song and controls, but does not restore the
remote playlist context.

A mixed queue starts with the shuffle mode the play asked for. It used to
also adopt shuffle left on Soloist from an earlier session, which turned
Shuffle on by itself and saved it as the listener's choice. After a restart,
**Play** on a restarted Soloist starts the remembered playlist again at the
saved song, so a mixed playlist rebuilds its queue rather than playing one
song alone.

**Play** on a playlist that opens with local songs starts at its first row,
so those songs play; it used to start at the first Spotify song. Clicking a
Local files row resolves the folder's songs from one lookup instead of
searching every loaded collection for each file. Stepping back with Previous
and then changing Shuffle no longer lines the interrupted song up twice.

The list handed to Soloist names the playlist, album, artist or Liked Songs
the mixed queue was started from, with the playlist's title when it is known,
as Spotify's own apps start a sorted or filtered playlist. The phone then shows
"Playing from" that playlist instead of "Play queue". The list still holds only
the Spotify songs before the next local file, so Soloist never plays into a
local row. A lone Spotify song before a local file is handed over the same way
as a one-song list. Songs from no such context keep the previous anonymous
list. Playback coming back to Soloist that names the mixed playlist still
carries the mixed queue on; this needs confirmation on a real phone.

Shuffle or Repeat changed on the phone while a mixed queue plays on Soloist
is taken up by the mixed queue: Shuffle reshuffles Next up, and Repeat
becomes the listener's choice. Soloist's own shuffle stays off, since it
plays the list in the order handed, so the phone shows Shuffle off, and
shows repeat-one while Soloist holds a song.

Any row of a mixed queue, in Playing next or Next up, can be removed with
**Remove from queue**.

Spotify never holds a mixed queue's whole playlist, so playback taken to the
phone and back, or a restarted Soloist, reports one song alone or only the
songs it was handed. Spotifast remembers
the mixed playlist: when playback comes back to Soloist on one of its songs,
the playlist carries on from that song and place, and after a restart the
remembered song and queue stand until **Play** resumes them. The phone itself
still plays the song alone; that part is Spotify's.

Shuffle and repeat are the listener's, remembered across restarts for
Soloist as for the built-in player. Every mixed play carries both, instead of
the repeat-one this controller holds Soloist in while it works, and playback
arriving on Soloist from the phone or a restart is set back to them. After a
restart with Shuffle on, the remembered Next up leads the new shuffled order,
and songs queued by hand are queued again. A queue read reports at most 100
upcoming songs.

On a playlist page, **Search in playlist** in the top bar filters its songs
while the list is scrolled, the same filter as the field by the Play button.

Startup waits at most about three seconds on the loading screen in all,
across Soloist's start, pairing and verification. While a ready Soloist has
not yet appeared in Spotify's device list, the list is read again every 0.75
seconds instead of every 12, so verification usually finishes in a second or
two. A song chosen before then waits for the player, as during recovery.

## Selecting a queue row

For this mod's mixed queue, selecting Next up advances occurrences in memory
and starts only the selected song, retaining the remaining manual/context
order, repeat/shuffle settings, and Previous history. A newer selection also
cancels obsolete playlist preparation without stopping the active queue ticker.

For ordinary owned Soloist playback, the app reads the live queue and sends
one Connect `skip_next` with the chosen entry's URI and UID through the signed-in
account's playback session. This path requires native verification against the
bundled Soloist version; a missing unique UID or rejected command reports an
error instead of issuing a series of audible skips. Without that playback
session there is no direct jump, so the click skips to the row one Next at a
time, as upstream does for every device. Row index plus URI resolves
the click against the live queue, so a simultaneous queue change involving
identical duplicates remains ambiguous. The built-in librespot player uses
upstream's behaviour since 0.17.2: the rows above the chosen one leave its
queue and one Next starts it. Other remote devices still step down one Next
per row.
