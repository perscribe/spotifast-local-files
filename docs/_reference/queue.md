---
title: The Queue's Rules
description: What the queue shows, what Add to queue does, and what the app promises about both.
nav_order: 2
---

The queue is the list of what plays next. It has two parts. On top,
under **Playing next**, are the songs you queued yourself. Below them,
under **Next up**, are the songs that come next in whatever playlist or
album is playing. Your songs always play first.

Beside **Playing next** is how many songs it holds and how long they last. The
length is left out while that of any of them is unknown. **Next up** has no
total, because the rows on show are not all that will play.

Above both, **Playing from** names where the playing song came from: the
playlist, album, artist, or podcast, which opens when clicked, Liked
Songs, or a radio named after the song, playlist, album, or artist it is
based on, which opens the radio's page. A page that lists songs opens with
the playing song selected and scrolled into view. The line shows only while
a song is playing from somewhere Spotify reports.

These are the rules the app follows. The queue tests in `src/app.rs`
check every one of them.

Starting and resuming are separate actions. With Shuffle off, a playlist's
**Play** button starts at its first available song in the selected order.
Double-clicking a row starts there, including with Shuffle on. **Play** in
the player bar resumes the current song at its paused position.

Since 0.10.0, the Shuffle button on a collection page changes the
global playback mode without starting that collection. It can be selected
before a playback device is active; the next **Play** uses the selection.
While another collection plays, toggling Shuffle changes that playback's mode
without switching to the page's collection. The queue then reflects the new
play order.

Since 0.8.0, starting a playlist in its original order explicitly
names its first available song from the loaded prefix. If that prefix is not
loaded, it requests playlist position zero. A page loaded from the middle
never becomes the beginning. This keeps the full Spotify playlist context;
the app does not replace it with a shortened list of loaded songs. A request
waiting for local playback to reconnect keeps the song chosen at the click.

Sorted and filtered views omit unavailable songs, and local files the local
files folder does not hold, from their playback requests. The displayed rows keep their positions, and selecting a
repeated song starts that occurrence. In a playlist's original order, a song
that appears more than once among the loaded rows starts at the chosen copy's
playlist position, provided the rows load from the beginning and no missing
or local entry comes before it; otherwise it starts by name, which plays the
first copy. A song started from a row marks only that row as playing and
loading; other copies in the same list look like ordinary rows until another
song plays. Another playlist that also holds the playing song shows it as an
ordinary row, since the song is not playing from there. A filtered playlist or
Liked Songs view
plays its matching songs in displayed order, including duplicates. An empty or entirely
unplayable view disables Play instead of starting the unfiltered context.

Since 0.9.0, starting another song on this computer keeps the
selected Repeat mode, with Shuffle on or off. Loading a playlist no longer
silently disables repeat in the playback engine.

Since 0.9.0, silencing the old song during a local track change
keeps the decoder paced while the replacement loads. Cached audio no longer
races to the end and causes an unwanted extra skip during that handoff.

Since 0.9.0, an unexpected local playback disconnect retains the
engine's in-memory playback state before closing the session. Reconnection
restores the same song and position, paused or playing, with its playlist
context, exact shuffle order, manually queued songs (including duplicates),
repeat settings, and pending context pages. This also works when the current
song came from the manual queue rather than the playlist. Playback started
on the replacement engine takes precedence over recovery.

Since 0.9.0, switching from another Connect device back to this
computer transfers that device's current song, position, and queue, including
manually queued copies. A paused session stays paused. The handoff itself does
not consume a queue row or restore an older queue saved on this computer.

1. **The list shows the play order.** The top row plays next, followed by the
   rows below it.

   Spotify pads a short queue by going round it again, back to the playing
   song, even with Repeat off. With Repeat off, Spotifast leaves out the
   rows from where the list comes back round, so a song started on its own,
   as a Recent row starts it, is not listed again under itself. Near the end
   of an album, Spotify may go round to the album's first song without
   showing where the album ends, so a few rows that will not play can stay.

2. **Add to queue adds a song to your part of the queue.** It goes after
   the songs you queued earlier and before the playlist's songs. Queue
   the same song twice and it plays twice. A double-click only counts
   once.

   **Play next** puts a song, or a selection of songs in displayed order,
   at the front of **Playing next**, before the songs already queued. It
   leaves the current song playing and keeps repeated songs as separate
   entries. Right-click a song or selection to find it beside **Add to queue**.
   It is enabled only while this computer is the active player, including
   when paused. Spotify does not let Spotifast insert at the front of another
   device's queue.

   A local file from a playlist queues like any other song, but only while
   this computer is the active player and the local files folder holds it:
   Spotify's queue refuses local files, so this computer's player queues
   them itself. Otherwise **Add to queue** and **Play next** are disabled
   for it, and a selection queues its other songs.

   Since 0.9.0, an album's **Add to queue** adds its playable songs
   in album order, including repeated songs. This also works for singles and
   EPs. A fully loaded album appears immediately. Otherwise, a loading notice
   appears while all its track pages are fetched, then its songs are appended
   together after the songs already queued. A failed fetch adds no partial
   album. Clear queue and sign-out cancel an album still being fetched;
   changing playback devices asks you to add it again on the new device.

   A playlist's **Add to queue**, in its right-click and **…** menus, works
   the same way: its playable songs follow in playlist order, repeats
   included, after the songs already queued. Unavailable songs stay out, and
   its local files follow the rule above. A fully loaded playlist appears
   immediately; otherwise its pages are read first and its songs are added
   together, and a failed read adds none of them.

   On another device, a rate limit delays additions instead of dropping them.
   Spotifast retries automatically after Spotify's requested wait and keeps
   later songs behind the album. Pending rows retain their known titles and
   durations. If Spotify permanently rejects an addition, only the rejected
   song and any unsent remainder of its album disappear; accepted songs stay.
   The rest of the list keeps up with the player meanwhile. A song queued for
   another device always goes to that device, also when this computer still
   holds a queue saved earlier.

   Songs queued in another Spotify app play in the order Spotify took them.
   Spotify's answers do not mark them, so they are listed under *Next up*
   until one is seen ahead of a song you queued here. Then both are under
   *Playing next*.

3. **When a song starts, its row leaves the queue.** It doesn't matter
   how it started: the song before it ended, you pressed Next, you
   clicked its queue row, or another device skipped to it. Only that
   occurrence leaves: another copy you queued remains until its own turn.
   Spotify's answers do not say which rows you queued. If the playlist's
   next song is also one you queued, a copy can be listed under the other
   heading after a quick change. A mixed queue says which rows are yours.

4. **Next removes the top row right away.** The app doesn't wait for
   Spotify to confirm it. Previous early in a song shows the song before
   right away where the app knows it: this computer's player keeps a list
   of the songs before, the mixed queue says where it steps back to, and a
   song started from a row of a loaded playlist, unshuffled, has the row
   above it. A play shuffled or from the top has no song before its first,
   so Previous there starts that song again and it stays shown. Otherwise,
   and close to the three seconds after which Previous restarts the song
   instead, the song shown waits for the player.

5. **Playing a row from the queue skips to it.** The rows above it are
   skipped and removed, as if you had pressed Next down to it. The rows
   below it stay, and the playlist keeps going afterwards. On this
   computer the rows above leave the queue without playing, so only the
   chosen song loads and no song in between is heard or named. Previous
   then returns to the song that was playing, not to a skipped row, and every
   queued song still plays before it, those from other apps included. Another
   device cannot have a song taken out of its queue, so it steps down to the
   row with one skip per row. In the local files mod, Soloist run by
   Spotifast jumps straight to the chosen row where its playback session
   allows (see the mod guide). A skip to or past a song that is still on its
   way to the device waits for it, so the song is not missed and played late.
   It waits for two seconds at most. After that the player skips to the song
   it has, and the late one returns to the top of the list. Pause never
   waits. Choosing another device or song drops a skip that still waits, and
   the songs it took off the list return to where they were. They also return
   when the player refuses a skip.

6. **Starting a playlist or album keeps your songs.** The rows underneath
   change to the new collection; your songs stay under **Playing next**
   and play before the collection continues. If you queue an album and then
   start it from the Library, its first song plays now and the separately
   queued album still follows. **Clear queue** removes those manual copies
   while keeping the playing album's remaining songs.

7. **Clear only removes your songs.** The trash button sits beside the
   *Playing next* heading and empties that section; the playlist's rows
   below stay. It shows while this computer is the player, or while
   Spotifast runs a mixed queue on your Soloist, because those are the
   queues the app can actually clear. **Undo** in the message puts the
   songs back, behind any you queued since.

8. **Changes appear immediately.** Spotifast updates the queue before Spotify
   confirms the change. For local playback, it updates its own player directly.

   Shuffle shows on its button in the frame it is pressed. A mixed queue
   (one holding local files) is Spotifast's own, so the app works out the
   new order itself, shows it in Next up in that same frame, and tells the
   queue to play exactly that order: no answer from before can bring the
   old order back. Turning Shuffle off brings back the playlist's order
   after the playing song. Songs you queued stay first and unchanged.

   This computer's player, an ordinary playlist on Soloist and a phone deal
   their own shuffled order, which nobody can know beforehand. There Next up
   shows its rows faded, with a spinner, until the player's order is read:
   at once from this computer's player, a moment later from Spotify. The
   list never shows an order as settled that then jumps to another.

   A double-clicked song shows as playing from the second click: its row,
   the player bar and Now playing. Its play is sent once a third click, which
   queues the song instead, can no longer come.

9. **Closing the app keeps the queue.** Spotifast saves it locally. When you
   resume the last song, it restores your queued songs and playlist position,
   and the playlist carries on after that song, even when it was paused or
   playing from a sorted view when you closed the app.

   A song you queue before the first **Play** waits behind the saved ones.
   Starting something else instead drops the saved songs, not the new one.
   While this computer's player starts, moving a saved song, or putting a
   song among them with **Play next** or a drop, makes them songs you queued
   here: they go to the player at once, in their new order.
   Pressing **Play** on whatever this computer's Soloist is paused on keeps them.
   Music that plays on another device drops them, as starting something else
   here does. A device that is merely paused there changes nothing. With such a device chosen, **Next** asks it for its own
   next song and takes none of the saved ones, a click on a saved row plays
   the rows from there on it, and a song you queue goes to it while the saved
   ones wait for this computer.

   A restarted Soloist reports the last song paused but without its playlist
   or queue. Until something plays, the queue saved at close stays on show,
   and **Play** starts that playlist again at the song and its saved position.
   A play on Soloist with Shuffle off also tells it so, because Soloist starts
   with whatever shuffle Spotify last remembered for the account.

   A song the playlist no longer holds, such as a recommendation that followed
   its end, plays on its own at its saved position, followed by your queued
   songs and, with Autoplay on, Spotify's recommendations for that song.

   A mixed queue (one holding local files) starts again from its whole
   playlist. Soloist opens holding only the short list it was last handed;
   that list is never played on or shuffled. Each queued song comes back
   once. Before the first **Play**, **Next**, **Shuffle queue** and a click
   on a row use the rows on show, and **Play** starts with that order.

10. **Old answers from Spotify are ignored.** Queue responses can be a few
    seconds late. Spotifast ignores stale responses and asks again. Your
    changes stay visible while it waits for confirmation.

Since 0.8.0, selecting several playlist rows and choosing
**Add to queue** preserves repeated occurrences in their selected order.
For example, selecting B, C, B adds all three rows. A repeated click still
counts once, and the notification reports only the rows actually added.

11. **Dragging within *Playing next* reorders it, only on this computer.**
    Neither the Web API nor librespot can reorder or insert into a live
    queue; the only way to change one is to clear it and re-add its songs
    in the new order, which reaches nothing but the engine actually playing
    them. So dropping a song, dragged from elsewhere, at a position in
    *Playing next* inserts it there, and dragging a row already in
    *Playing next* elsewhere in the same section moves it, only while this
    computer is the active player. A row of *Playing next* also moves
    within it while Spotifast runs a mixed queue (one holding local files)
    on your Soloist, since that queue is Spotifast's own. Otherwise every
    drop from elsewhere still just adds to the end, exactly like **Add to
    queue**, and a *Playing next* row dropped back on the queue changes
    nothing: it is already queued, so it never gains a copy. *Next up* is never a drop
    target: it plays from the current context, not from a list Spotifast
    can rewrite. While *Playing next* is empty, drop the song on the player
    bar's Queue button instead.

12. **A song you queued can be removed on its own, only on this
    computer.** Right-click a row under *Playing next*, or open its **…**
    menu, and choose **Remove from queue**. Only that row leaves: other
    copies of the song stay, and so does *Next up*. Like a move, this
    rewrites the queue by clearing it and re-adding the rest, so it is
    offered only while this computer is the active player. *Next up* rows
    have no such entry; they play from the current context.

    A playlist with local files playing on Soloist is the exception: its
    queue is Spotifast's own, so any row, in *Playing next* or *Next up*,
    has **Remove from queue**. A removed *Next up* row stays out for the
    rest of that play, repeats included; other copies of the song stay.

13. **Triple-clicking a song queues it.** A double click still plays the
    song, after the short window in which a third click could follow; that
    third click adds the song to *Playing next* instead of playing it.

14. **Shuffle queue reshuffles what comes next.** The round shuffle button at
    the bottom of the queue panel gives *Next up* a new random order at once,
    while the song keeps playing. Shuffle turns on, the player deals its
    fresh order, and the queue is read again to show it, as Shuffle does
    (rule 8). Songs you queued yourself stay first.

    A mixed queue shuffles only the songs still ahead, so a song already
    heard does not come back. The built-in player and an ordinary playlist
    on Soloist are shuffled by Spotify's player, which deals the whole
    playlist again.
