# Changelog

What changed in this modified version. Changes in Spotifast itself are in
[its releases](https://github.com/crmne/spotifast/releases).

## 1.1.8

- **The account menu holds still at any zoom.** With the app zoomed to a size such as 90%, the menu under your picture stepped a pixel to the side and back several times a second while a song played. It now stays put.

## 1.1.7

- **Next in queue in the Now Playing view.** Below the credits, a card lists what plays next as the Queue does: your **Playing next** songs, then **Next up**. It shows five, and **Show all** opens the rest in place. Its rows are the Queue's own, so a song plays, drags and leaves the queue the same way. **Shuffle** and **Repeat** sit in its heading, and **Open queue** opens the Queue.
- **Full credits.** The Credits card now names the people Spotify credits on the song, as its desktop app does, with what each did ("Composer • Lyricist"). **Show all** opens everyone under **Artist**, **Composition & Lyrics** and **Production & Engineering**, with **Follow** beside each artist. A song Spotify has no credits for shows its artists, as before.
- **The Now Playing cover sits in the middle.** It and the cards below it were a little closer to the left edge than the right; now they are as far from both.

## 1.1.6

- **The account menu stays still.** The menu under your picture at the top right no longer moves around while it is open; it stays where it opened until you close it or resize the window.
- **The Tray icon setting shows its result.** A preview beside **Colour**, **White** and **Black** shows the icon as you choose, since Windows often keeps the real one behind the arrow (^) beside the clock.
- **The quality badge says what it means.** Hovering `Vorbis 160` now starts with "Playing as Vorbis, 160 kbit/s". When Spotify plays lower than your **Audio quality** setting, the badge carries an info mark, and clicking the badge opens that setting.
- **Start with your computer keeps working after the app moves.** If Windows was set to start a copy of Spotifast that no longer exists, the app now registers itself again in its place.

## 1.1.5

- **A song you start no longer flicks back to the song before** on Soloist or in a mixed playlist when Spotify's player keeps naming the old song for more than a few seconds. Once Spotify's queue says the new song plays, it stays on show, and **Playing from** keeps its playlist or album. On this computer's player, three quick starts in a row no longer show the second song for a moment when the third chooses a song again that was playing before.

## 1.1.4

- **Find Japanese names by typing romaji.** A word in the playlist, Liked Songs, Local Files and library filters also finds the kana or kanji it spells: `kaibutsu` finds 怪物, `harujion` finds ハルジオン, and `tokyo` or `toukyou` finds 東京. Spellings like `si` and `shi`, long vowels and doubled letters count the same, and a kanji's reading changes in a compound as Japanese does (`nippon` and `nihon` both find 日本). The readings are built into the app, so nothing you type is sent anywhere.

## 1.1.3

- **Now Playing view.** A new button beside **Lyrics** in the player bar opens the playing song in the right panel, as in Spotify: a large cover, the title and artists, a preview of the lyrics that follows the song, and the credits. Click the cover or title to go to the song where it plays from, the preview to open the full lyrics, and a name to open that artist. It takes the Queue's place, like Lyrics and Listening activity, and stays open the next time you start the app.

## 1.1.2

- **Songs queued just before Next no longer show twice or go missing.** A Next that reaches Spotify before the songs it skips to gives them back once Spotify lists them, a song held back by Spotify's rate limit lands ahead of songs queued after it, and a refused Next no longer undoes a song started after it.
- **Previous and Next to a song the app cannot name** now learn where they landed from Spotify's next answer, so a song queued behind it plays and leaves **Playing next**. On this computer's player, a song ending just as you jump down the queue, or as Next passes a song with a copy queued, no longer leaves a row behind or drops a later copy.
- **Previous right after starting a playlist or album** from the top, or shuffled, keeps the song you started, as Spotify restarts it, instead of flicking back to the song before. Moving playback to your phone before any device has answered now gives it the Shuffle and Repeat the app shows, and a queued song that a start replaces as it loads on this computer leaves **Playing next**.
- **Previous shows the song before at once** on this computer's player, in a mixed playlist, and in an unshuffled playlist started from one of its rows. Elsewhere, and near the three seconds after which Previous restarts the song instead, it still waits for the player.
- **Shuffle and Repeat change only when you change them.** A skip on your phone, an answer from before the song you chose, or a Repeat chosen while a skip was on its way no longer turns them back, and a mode changed on the device you moved playback to now shows.
- **Queued songs stay in line in more cases.** A song you skipped to is no longer mistaken later for its queued copy starting, clicking one of two queued copies of a song no longer leaves the rest of the queue behind, and **Play next** or a drag while your saved queue from last time waits now keeps the saved songs, in their new order, instead of dropping them. A refused Next to a queued copy of the song playing gives its row back, and the saved queue stays when you press **Play** on a paused phone before it has answered.

## 1.1.1

- **Shuffle shows at once.** The Shuffle button changes on the click. In a mixed playlist on Soloist, **Next up** shows the new order in the same moment; on other players it fades with a spinner until the player says its new order, instead of showing an order that then jumps.
- **A double-clicked song plays at once.** It shows as playing from the second click instead of about 0.3 seconds later. A third click still queues it.
- **Albums and mixed playlists started from their Play button** show their first song at once.
- A song started on another device, or on Soloist, no longer flicks back to the song before when Spotify answers late, and its playlist no longer disappears from **Playing from**.
- On opening, the app shows the Shuffle and Repeat your phone plays with, and a Repeat changed on your phone while a song loads here stays.
- Next leaves repeat-one even before Soloist reports it.
- Queued songs are kept in more cases: a song queued that the playlist plays next on the built-in player, a song queued behind itself, a queue row jumped to and then skipped, a shuffle Spotify confirms late, and a song that ends while you move or remove one on the built-in player, which could leave a hidden copy that played instead of the next song shown.
- The search field and sort menu move to their own row in a narrow window instead of covering the Play button.
- Translated names are asked for on album, audiobook and prerelease pages too.
- **Soloist's quality badge explains a lower quality.** Spotify can set Soloist's audio quality on its servers, which overrides the **Audio quality** setting, so a song could show `Vorbis 160` under Very high with no reason given. Hovering the badge now says why.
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
