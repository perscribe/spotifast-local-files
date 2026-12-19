# Changelog

What changed in this modified version. Changes in Spotifast itself are in
[its releases](https://github.com/crmne/spotifast/releases).

## Unreleased

- **Soloist's quality badge explains a lower quality.** Spotify can set Soloist's audio quality on its servers, which overrides the **Audio quality** setting, so a song could show `Vorbis 160` under Very high with no reason given. Hovering the badge now says why.
- **Now Playing view**: the button beside Lyrics in the player bar opens the playing song on the right, as in Spotify, with a large cover, clickable artists, lyrics that follow the song and credits. It takes the Queue's place, and the Queue takes it back.
- **Lyrics light up word by word** when they time each word: Spotify's syllable-synced lyrics, and enhanced LRC from a `.lrc` file, a file's tags or LRCLIB. Lyrics timed by the line still light up a line at a time.

## 1.1.0

- **Local Files** is spelled like Spotify's, with its own green folder tile instead of a computer icon.
- A song chosen for your phone or another device starts its clock as soon as Spotify says it started there.
- **Playing on** names the device you switch to at once.
- Starting a song in another playlist keeps shuffle on. It could turn off by itself about two seconds later, most often in a mixed playlist on Soloist.
- Soloist or a phone that reports the shuffle or repeat from before your choice is told yours again, instead of playing on without it.
- On the built-in player, repeat changed from your phone shows in the app too.
- A quick Like then Unlike no longer turns the heart back on.
- A local file started in a mixed playlist shows as playing at once.
- Queued songs are no longer lost or brought back when Spotify answers late after a move, a Previous, or a removal made while Spotify was busy.
- Soloist plays at **Very high** (320 kbit/s) until you choose another audio quality. A quality you chose stays.
- Artist, song and album names appear in your language everywhere, as Spotify translates them: 結束バンド is "kessoku band" in playlists, search and the queue too, as in the player bar. Turn off **Translated names** in Settings to see the original names.

## 1.0.0

First public release, based on Spotifast 0.18.0.

- Choose a music folder and its songs appear as **Local files** in Your Library.
- Add local songs to your Spotify playlists, and play mixed playlists in one queue.
- Remove, reorder and reshuffle songs in a mixed queue.
- **Save in** puts a song in Liked Songs and several playlists at once.
- Song filters ignore accents, punctuation and word order.
- Undo for songs removed from a playlist.
- A sleep timer in the player bar.
- New versions download and install by themselves the next time the app starts. You can turn this off.
- The queue no longer doubles, loses or brings back songs, and comes back whole after a restart.
- **Clear queue** works in playlists with local files, with **Undo**.
- Closing in full screen lyrics no longer leaves the next start stuck in full screen (Spotifast #1536).
- A sorted or filtered playlist playing on Soloist keeps its playing song marked (Spotifast #1517).
- Starting again soon after quitting while Soloist played uses Soloist rather than the built-in player (Spotifast #1572).
- **Previous** on the first song starts it again instead of stopping or jumping to the last one (Spotifast #1590).
- Local songs can be removed from a playlist, alone, with Spotify songs or through **Save in** (Spotifast #1535).
- Files added while a local song plays can be played after **Refresh**, without restarting playback.
- Hovering a grey local song says why it cannot play.
- **J** goes to the playing song in its playlist.
- **Ctrl+Z** undoes removing songs from a playlist while the notice with **Undo** shows.
- **Playing next** shows how many songs it holds and how long they last.
- Choosing a song while your phone or another device plays starts it sooner, and the old song no longer flashes back while that device catches up.
- Pressing **Previous** twice quickly keeps every queued song, however many there are.

More in the [release notes](packaging/release-notes/v1.0.0.md).
