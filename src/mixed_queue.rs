//! Occurrence-based queue for a playlist shared by Soloist and local files.
//! Positions, rather than URIs, distinguish repeated copies of a song.

use std::collections::VecDeque;

// Previous retains a useful recent history without growing for days on repeat.
const HISTORY_LIMIT: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Context,
    Track,
}

#[derive(Clone, Debug)]
pub struct Queue<T> {
    items: Vec<Option<T>>,
    free: Vec<usize>,
    order: Vec<usize>,
    cursor: usize,
    current: usize,
    manual: VecDeque<usize>,
    history: VecDeque<usize>,
    pub repeat: Repeat,
}

impl<T> Queue<T> {
    pub fn new(items: Vec<T>, start: usize) -> Option<Self> {
        if start >= items.len() {
            return None;
        }
        Some(Self {
            order: (0..items.len()).collect(),
            items: items.into_iter().map(Some).collect(),
            free: Vec::new(),
            cursor: start,
            current: start,
            manual: VecDeque::new(),
            history: VecDeque::new(),
            repeat: Repeat::Off,
        })
    }

    pub fn current(&self) -> &T {
        self.items[self.current]
            .as_ref()
            .expect("live current occurrence")
    }

    /// The occurrence at this index, while it is still held.
    pub fn item(&self, index: usize) -> Option<&T> {
        self.items.get(index)?.as_ref()
    }

    pub fn update_current(&mut self, item: T) {
        self.items[self.current] = Some(item);
    }

    pub fn upcoming(&self) -> impl Iterator<Item = &T> {
        self.manual
            .iter()
            .chain(self.order.iter().skip(self.cursor + 1))
            .map(|index| {
                self.items[*index]
                    .as_ref()
                    .expect("live upcoming occurrence")
            })
    }

    pub fn add(&mut self, item: T) {
        let index = if let Some(index) = self.free.pop() {
            self.items[index] = Some(item);
            index
        } else {
            self.items.push(Some(item));
            self.items.len() - 1
        };
        self.manual.insert(self.end_of_hand_queued(), index);
    }

    /// Songs queued by hand come first. A playlist's song that Previous left
    /// may wait behind them.
    pub fn end_of_hand_queued(&self) -> usize {
        if self.manual.is_empty() {
            return 0;
        }
        let order: std::collections::HashSet<usize> = self.order.iter().copied().collect();
        let mut manual = self.manual.iter();
        manual
            .position(|index| order.contains(index))
            .unwrap_or(self.manual.len())
    }

    /// Move pending manual occurrences into a replacement context without
    /// copying metadata or carrying the old context/history along. A song of
    /// the old context that Previous left waiting stays behind with it.
    pub fn into_manual(mut self) -> Vec<T> {
        let order = std::mem::take(&mut self.order);
        self.manual
            .into_iter()
            .filter(|index| !order.contains(index))
            .filter_map(|index| self.items[index].take())
            .collect()
    }

    /// Consume a displayed occurrence without starting any intervening audio.
    pub fn jump(&mut self, index: usize) -> bool {
        if self.upcoming().nth(index).is_none() {
            return false;
        }
        for _ in 0..=index {
            self.advance(false);
        }
        // The rows above the chosen one were consumed, not played: Previous
        // returns to the song that was playing, not to a skipped row.
        for _ in 0..index {
            if let Some(skipped) = self.history.pop_back() {
                self.release(skipped);
            }
        }
        true
    }

    /// How many songs queued by hand come before the context's.
    pub fn manual_len(&self) -> usize {
        self.manual.len()
    }

    /// Makes the occurrence at this position of `upcoming()` the current
    /// one, as when a player moved on by itself. Context rows above it are
    /// passed over; queued rows above it keep their places, so a song that
    /// was added meanwhile still plays next.
    pub fn play_at(&mut self, index: usize) -> bool {
        if self.upcoming().nth(index).is_none() {
            return false;
        }
        let next = if index < self.manual.len() {
            self.manual.remove(index).expect("a queued occurrence")
        } else {
            self.cursor += 1 + index - self.manual.len();
            self.order[self.cursor]
        };
        self.history.push_back(self.current);
        self.current = next;
        if self.history.len() > HISTORY_LIMIT
            && let Some(expired) = self.history.pop_front()
        {
            self.release(expired);
        }
        true
    }

    /// Frees a slot added by hand once nothing holds it any more.
    fn release(&mut self, index: usize) {
        if !self.order.contains(&index)
            && index != self.current
            && !self.manual.contains(&index)
            && !self.history.contains(&index)
        {
            self.items[index] = None;
            self.free.push(index);
        }
    }

    pub fn advance(&mut self, natural: bool) -> bool {
        if natural && self.repeat == Repeat::Track {
            return true;
        }
        let next = if let Some(index) = self.manual.pop_front() {
            index
        } else if self.cursor + 1 < self.order.len() {
            self.cursor += 1;
            self.order[self.cursor]
        } else if self.repeat == Repeat::Context {
            self.cursor = 0;
            self.order[0]
        } else {
            return false;
        };
        self.history.push_back(self.current);
        self.current = next;
        // A removed row shortens `order`, so its length no longer tells
        // context slots from slots added by hand; `release` checks holders.
        if self.history.len() > HISTORY_LIMIT
            && let Some(expired) = self.history.pop_front()
        {
            self.release(expired);
        }
        true
    }

    pub fn previous(&mut self) -> bool {
        let Some(previous) = self.previous_slot() else {
            return false;
        };
        if self.history.back() == Some(&previous) {
            self.history.pop_back();
        }
        if self.cursor > 0 && self.order.get(self.cursor) == Some(&self.current) {
            // Leaving a context song moves the cursor back, so it plays next
            // from the context itself. Holding it in front instead left it
            // twice in line after a shuffle change, and a song queued then
            // waited behind it.
            self.cursor -= 1;
        } else {
            // Otherwise the interrupted occurrence plays next, though not
            // before songs queued by hand if it is the playlist's.
            let at = if self.order.contains(&self.current) {
                self.end_of_hand_queued()
            } else {
                0
            };
            self.manual.insert(at, self.current);
        }
        self.current = previous;
        self.settle_line();
        true
    }

    /// Where [`previous`](Self::previous) steps back to: the last song
    /// heard, or before any, the context occurrence ahead of this one.
    fn previous_slot(&self) -> Option<usize> {
        self.history.back().copied().or_else(|| {
            // A playlist can start at any occurrence, before history exists.
            let current = self.order.iter().position(|index| *index == self.current)?;
            current.checked_sub(1).map(|index| self.order[index])
        })
    }

    /// The song [`previous`](Self::previous) would step back to.
    pub fn previous_item(&self) -> Option<&T> {
        self.items.get(self.previous_slot()?)?.as_ref()
    }

    fn settle_line(&mut self) {
        settle(&mut self.order, self.cursor, self.current, &mut self.manual);
    }

    /// Deals the context's remaining rows again, and only those: songs heard
    /// already do not come back, and songs queued by hand stay first.
    pub fn deal_ahead(&mut self, deal: impl FnOnce(&mut [usize])) {
        let ahead = (self.cursor + 1).min(self.order.len());
        deal(&mut self.order[ahead..]);
    }

    /// The caller supplies a permutation, making shuffle deterministic in tests.
    /// The current occurrence stays first; manually queued songs retain priority.
    pub fn reorder(&mut self, order: Vec<usize>) -> bool {
        let Some(line) = self.line().reordered(order) else {
            return false;
        };
        self.order = line.order;
        self.cursor = line.cursor;
        self.manual = line.manual;
        true
    }

    /// Where every occurrence waits, without the songs.
    pub fn line(&self) -> Line {
        Line {
            order: self.order.clone(),
            cursor: self.cursor,
            current: self.current,
            manual: self.manual.clone(),
        }
    }

    /// Moves the context occurrences matching `wanted`, in that order, to
    /// just after the current song; the rest keep their order behind them.
    /// Each occurrence is used once, and a wanted song the context lacks is
    /// skipped.
    pub fn put_first<S>(&mut self, wanted: &[S], same: impl Fn(&T, &S) -> bool) -> bool {
        let Some(at) = self.order.iter().position(|index| *index == self.current) else {
            return false;
        };
        let (head, rest) = self.order.split_at(at + 1);
        let mut rest: Vec<Option<usize>> = rest.iter().copied().map(Some).collect();
        let mut front = Vec::with_capacity(wanted.len());
        for want in wanted {
            if let Some(slot) = rest.iter_mut().find(|slot| {
                slot.and_then(|index| self.item(index))
                    .is_some_and(|item| same(item, want))
            }) {
                front.extend(slot.take());
            }
        }
        let order = head
            .iter()
            .copied()
            .chain(front)
            .chain(rest.into_iter().flatten())
            .collect();
        self.reorder(order)
    }

    /// Takes the occurrence at this position of `upcoming()` out of line,
    /// a queued copy or a context row alike. Other copies of the song stay.
    /// A removed context row is gone for this play, repeats included.
    pub fn remove(&mut self, index: usize) -> bool {
        if index < self.manual.len() {
            let Some(removed) = self.manual.remove(index) else {
                return false;
            };
            // Previous can put a context occurrence back in front; only a
            // slot that was added by hand and is held nowhere else is freed.
            if !self.order.contains(&removed)
                && removed != self.current
                && !self.manual.contains(&removed)
                && !self.history.contains(&removed)
            {
                self.items[removed] = None;
                self.free.push(removed);
            }
            return true;
        }
        let at = self.cursor + 1 + (index - self.manual.len());
        if at >= self.order.len() {
            return false;
        }
        // The slot keeps its item: history may still step back onto it.
        self.order.remove(at);
        true
    }

    /// Moves the queued copy at `from` among the manually queued rows so it
    /// lands before the row now at `to`; `to` equal to the count puts it
    /// last. Context rows are never moved: they play from the context.
    pub fn move_manual(&mut self, from: usize, to: usize) -> bool {
        let len = self.manual.len();
        if from >= len || to > len || to == from || to == from + 1 {
            return false;
        }
        let Some(slot) = self.manual.remove(from) else {
            return false;
        };
        let at = if to > from { to - 1 } else { to };
        self.manual.insert(at, slot);
        true
    }

    /// The context occurrence a reorder keeps in front: the current song, or
    /// while a queued song plays, the last context song heard.
    #[cfg(test)]
    pub fn anchor(&self) -> usize {
        anchor(&self.order, self.cursor, self.current)
    }

    #[cfg(test)]
    pub fn context_order(&self) -> Vec<usize> {
        self.order.clone()
    }

    #[cfg(test)]
    pub fn current_index(&self) -> usize {
        self.current
    }
}

fn anchor(order: &[usize], cursor: usize, current: usize) -> usize {
    if order.contains(&current) {
        current
    } else {
        order[cursor]
    }
}

/// Keeps every occurrence in one place. A context song that plays again
/// after Previous leaves the rows ahead, and one that waits in front is not
/// also dealt into them.
fn settle(order: &mut Vec<usize>, cursor: usize, current: usize, manual: &mut VecDeque<usize>) {
    let ahead = cursor + 1;
    if let Some(at) = order.iter().skip(ahead).position(|index| *index == current) {
        let playing = order.remove(ahead + at);
        order.insert(cursor, playing);
    }
    let waiting = &order[ahead.min(order.len())..];
    manual.retain(|index| *index != current && !waiting.contains(index));
}

/// Where the occurrences of a [`Queue`] wait, without the songs. It is all
/// an order change needs, so the app works out the line a Shuffle leads to
/// and shows it at once, and the player is then told that very order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// The context's occurrences in the order they play.
    pub order: Vec<usize>,
    /// Where in `order` the context has got to.
    pub cursor: usize,
    /// The occurrence playing.
    pub current: usize,
    /// Occurrences waiting in front of the context: those queued by hand.
    pub manual: VecDeque<usize>,
}

impl Line {
    /// The occurrences ahead, in the order they play.
    pub fn upcoming(&self) -> impl Iterator<Item = usize> + '_ {
        self.manual
            .iter()
            .chain(self.order.iter().skip(self.cursor + 1))
            .copied()
    }

    /// The line `order` leads to: the occurrence playing, or while a queued
    /// song plays the last context song heard, stays where the line is, and
    /// songs queued by hand stay first. `None` unless `order` holds exactly
    /// the context's occurrences.
    pub fn reordered(&self, order: Vec<usize>) -> Option<Line> {
        let mut sorted = order.clone();
        sorted.sort_unstable();
        let mut expected = self.order.clone();
        expected.sort_unstable();
        if sorted != expected || self.order.is_empty() {
            return None;
        }
        let anchor = anchor(&self.order, self.cursor, self.current);
        let cursor = order.iter().position(|index| *index == anchor)?;
        let mut line = Line {
            order,
            cursor,
            current: self.current,
            manual: self.manual.clone(),
        };
        settle(&mut line.order, line.cursor, line.current, &mut line.manual);
        Some(line)
    }

    /// The order Shuffle turning on deals: the whole context, dealt by
    /// `deal`, with the song it leaves from first, so the rest lie ahead.
    pub fn shuffled(&self, deal: impl FnOnce(&mut [usize])) -> Vec<usize> {
        let mut order = self.unshuffled();
        if order.is_empty() {
            return order;
        }
        deal(&mut order);
        let anchor = anchor(&self.order, self.cursor, self.current);
        if let Some(at) = order.iter().position(|index| *index == anchor) {
            order.swap(0, at);
        }
        order
    }

    /// The context's own order, which Shuffle turning off goes back to.
    pub fn unshuffled(&self) -> Vec<usize> {
        let mut order = self.order.clone();
        order.sort_unstable();
        order
    }

    /// The order Shuffle queue deals: only the rows still ahead, so a song
    /// heard already does not come back.
    pub fn dealt_ahead(&self, deal: impl FnOnce(&mut [usize])) -> Vec<usize> {
        let mut order = self.order.clone();
        let ahead = (self.cursor + 1).min(order.len());
        deal(&mut order[ahead..]);
        order
    }
}

/// Where rows named from a list on show wait now. Songs that started since
/// moved every row up by as many places, and need no more than that: a row
/// above those has played. Otherwise each row counts only in its own place.
pub fn moved_up<T: PartialEq>(rows: &[(usize, T)], line: &[T]) -> Vec<usize> {
    let places = |started: usize| -> Vec<Option<usize>> {
        rows.iter()
            .filter_map(|(index, song)| {
                let at = index.checked_sub(started)?;
                Some((line.get(at) == Some(song)).then_some(at))
            })
            .collect()
    };
    let last = rows.iter().map(|(index, _)| *index).max().unwrap_or(0);
    (0..=last)
        .map(places)
        .find_map(|places| places.into_iter().collect::<Option<Vec<usize>>>())
        .unwrap_or_else(|| places(0).into_iter().flatten().collect())
}

/// Where the rows to take out wait now. The list on show had `by_hand` songs
/// queued by hand on top and `line` has `queued` of them: a playlist's row
/// never stands for a queued copy of its song, nor the other way round.
pub fn rows_to_remove(
    rows: &[(usize, String)],
    by_hand: usize,
    line: &[&str],
    queued: usize,
) -> Vec<usize> {
    let rows: Vec<_> = rows
        .iter()
        .map(|(index, uri)| (*index, (*index < by_hand, uri.as_str())))
        .collect();
    let line: Vec<_> = line
        .iter()
        .enumerate()
        .map(|(at, uri)| (at < queued, *uri))
        .collect();
    moved_up(&rows, &line)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The occurrences in line, queued by hand first.
    fn line(queue: &Queue<usize>) -> Vec<usize> {
        let context = queue.order.iter().skip(queue.cursor + 1);
        queue.manual.iter().chain(context).copied().collect()
    }

    /// What must hold after anything a listener can do.
    fn check(queue: &Queue<usize>, ran: &[String]) {
        let mut seen = line(queue);
        assert_eq!(queue.upcoming().count(), seen.len(), "{ran:?}");
        assert!(!seen.contains(&queue.current), "plays and waits: {ran:?}");
        let rows = seen.len();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), rows, "a row is in line twice: {ran:?}");
        let mut order = queue.order.clone();
        order.sort_unstable();
        order.dedup();
        assert_eq!(order.len(), queue.order.len(), "{ran:?}");
        for held in seen.iter().chain(&order).chain(&queue.history) {
            assert!(queue.items[*held].is_some(), "a lost row: {ran:?}");
        }
        for free in &queue.free {
            assert!(queue.items[*free].is_none(), "{ran:?}");
        }
    }

    /// Thousands of listeners pressing everything in any order.
    #[test]
    fn no_row_is_ever_in_line_twice() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = move |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % limit.max(1) as u64) as usize
        };
        for _ in 0..20_000 {
            let songs = 1 + below(9);
            let mut queue = Queue::new((0..songs).collect(), below(songs)).unwrap();
            let mut ran = vec![format!("new {songs} at {}", queue.current)];
            let mut added = 100;
            for _ in 0..40 {
                let waiting = queue.upcoming().count();
                let manual = queue.manual_len();
                let before = queue.manual.clone();
                match below(13) {
                    0 | 1 => {
                        ran.push("next".into());
                        queue.advance(false);
                    }
                    2 => {
                        ran.push("ended".into());
                        queue.advance(true);
                    }
                    3 | 4 => {
                        ran.push("previous".into());
                        queue.previous();
                    }
                    5 => {
                        added += 1;
                        ran.push("add".into());
                        queue.add(added);
                        assert_eq!(queue.manual_len(), manual + 1, "{ran:?}");
                    }
                    6 => {
                        let at = below(waiting + 1);
                        ran.push(format!("remove {at}"));
                        assert_eq!(queue.remove(at), at < waiting, "{ran:?}");
                    }
                    7 => {
                        let (from, to) = (below(manual + 1), below(manual + 2));
                        ran.push(format!("move {from} {to}"));
                        queue.move_manual(from, to);
                        assert_eq!(queue.manual_len(), manual, "{ran:?}");
                    }
                    8 => {
                        let at = below(waiting + 1);
                        ran.push(format!("jump {at}"));
                        let row = line(&queue).get(at).copied();
                        assert_eq!(queue.jump(at), row.is_some(), "{ran:?}");
                        assert!(row.is_none_or(|row| row == queue.current), "{ran:?}");
                    }
                    9 => {
                        let mut order = queue.context_order();
                        for last in (1..order.len()).rev() {
                            order.swap(last, below(last + 1));
                        }
                        if let Some(at) = order.iter().position(|row| *row == queue.anchor()) {
                            order.swap(0, at);
                        }
                        ran.push(format!("shuffle {order:?}"));
                        assert!(queue.reorder(order), "{ran:?}");
                        // Songs queued by hand stay, in their order.
                        let by_hand = |rows: &VecDeque<usize>| -> Vec<usize> {
                            let rows = rows.iter().copied();
                            rows.filter(|row| !queue.order.contains(row)).collect()
                        };
                        assert_eq!(by_hand(&before), by_hand(&queue.manual), "{ran:?}");
                    }
                    10 => {
                        let ahead = |queue: &Queue<usize>| {
                            let mut rows = line(queue);
                            rows.sort_unstable();
                            rows
                        };
                        let rows = ahead(&queue);
                        ran.push("deal ahead".into());
                        queue.deal_ahead(|rows| rows.reverse());
                        assert_eq!(ahead(&queue), rows, "{ran:?}");
                        assert_eq!(queue.manual, before, "{ran:?}");
                    }
                    11 => {
                        let at = below(waiting + 1);
                        ran.push(format!("plays {at}"));
                        let row = line(&queue).get(at).copied();
                        assert_eq!(queue.play_at(at), row.is_some(), "{ran:?}");
                        assert!(row.is_none_or(|row| row == queue.current), "{ran:?}");
                    }
                    _ => {
                        queue.repeat = [Repeat::Off, Repeat::Context, Repeat::Track][below(3)];
                        ran.push(format!("{:?}", queue.repeat));
                    }
                }
                check(&queue, &ran);
            }
        }
    }

    #[test]
    fn an_interrupted_playlist_song_does_not_follow_into_the_next_playlist() {
        let mut queue = Queue::new(vec!["a", "b", "c"], 0).unwrap();
        queue.add("queued");
        assert!(queue.jump(2));
        queue.add("later");
        assert!(queue.previous());
        assert_eq!(queue.into_manual(), ["later"]);
    }

    /// Shuffle queue late in a playlist brought back every song heard.
    #[test]
    fn dealing_ahead_never_brings_back_a_song_already_heard() {
        let mut queue = Queue::new((0..10).collect(), 0).unwrap();
        for _ in 0..6 {
            assert!(queue.advance(false));
        }
        queue.add(50);
        queue.deal_ahead(|rows| rows.reverse());
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), [50, 9, 8, 7]);
    }

    /// Jump ahead, go back, then shuffle: the song that was interrupted
    /// waited in front and was dealt into the new order as well.
    #[test]
    fn shuffling_after_previous_keeps_the_interrupted_song_once() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 0).unwrap();
        assert!(queue.jump(1));
        assert!(queue.previous());
        assert_eq!(queue.current(), &"a");
        assert!(queue.reorder(vec![0, 3, 2, 1]));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["d", "c", "b"]
        );
    }

    #[test]
    fn queue_jump_preserves_occurrences_manual_tail_and_repeat() {
        for repeat in [Repeat::Off, Repeat::Track, Repeat::Context] {
            let mut queue = Queue::new(vec!["start", "same", "middle", "same", "tail"], 0).unwrap();
            queue.repeat = repeat;
            queue.add("manual");
            queue.add("same");
            queue.add("manual-tail");
            assert!(queue.jump(1));
            assert_eq!(queue.current(), &"same");
            assert_eq!(
                queue.upcoming().copied().collect::<Vec<_>>(),
                ["manual-tail", "same", "middle", "same", "tail"]
            );
            assert!(queue.jump(3));
            assert_eq!(queue.current, 3, "the second context duplicate was chosen");
            assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), ["tail"]);
            assert_eq!(queue.repeat, repeat);
            assert!(!queue.jump(9));
            assert_eq!(queue.current(), &"same");
            assert!(queue.previous());
            assert_eq!(
                queue.current, 6,
                "Previous returns to the song that was playing, not a skipped row"
            );
        }
    }

    #[test]
    fn previous_after_a_queue_jump_returns_to_the_song_that_was_playing() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 0).unwrap();
        queue.add("m");
        assert!(queue.jump(2));
        assert_eq!(queue.current(), &"c");
        assert!(queue.previous());
        assert_eq!(queue.current(), &"a");
        // The consumed rows are not queued again; `c` plays next.
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), ["c", "d"]);
        // The skipped manual slot was released.
        assert_eq!(queue.items.iter().filter(|item| item.is_some()).count(), 4);
    }

    /// A song queued after Previous waited behind the playlist's song that
    /// Previous had left.
    #[test]
    fn a_song_queued_after_previous_plays_before_the_context() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 0).unwrap();
        assert!(queue.jump(1));
        assert_eq!(queue.current(), &"c");
        assert!(queue.previous());
        assert_eq!(queue.current(), &"a");
        assert_eq!(queue.manual_len(), 0);
        queue.add("q");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["q", "c", "d"]
        );
    }

    /// Previous pressed twice put the playlist's song ahead of those queued
    /// by hand, which then no longer counted as queued.
    #[test]
    fn songs_queued_by_hand_stay_first_after_previous_twice() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 1).unwrap();
        assert!(queue.jump(1));
        assert_eq!(queue.current(), &"d");
        queue.add("q");
        assert!(queue.previous());
        assert!(queue.previous());
        assert_eq!(queue.current(), &"a");
        queue.add("r");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["q", "r", "b", "d"]
        );
    }

    #[test]
    fn rows_named_before_a_song_started_are_found_again() {
        let clear = [(0, "x"), (1, "m"), (2, "x")];
        assert_eq!(moved_up(&clear, &["x", "m", "x", "c"]), [0, 1, 2]);
        assert_eq!(moved_up(&clear, &["m", "x", "c"]), [0, 1]);
        assert_eq!(moved_up(&clear, &["x", "c"]), [0]);
        assert_eq!(moved_up(&[(2, "m")], &["b", "m"]), [1]);
        // Another change: only rows still in place are meant.
        assert_eq!(moved_up(&[(0, "x"), (1, "m")], &["x", "c"]), [0]);
        assert!(moved_up(&[(0, "x")], &["m", "x"]).is_empty());
    }

    /// The playlist's row was named from a list before a reshuffle, and the
    /// copy queued by hand went in its place.
    #[test]
    fn removing_a_playlist_row_spares_the_queued_copy() {
        let next = [(1, "x".to_string())];
        assert!(rows_to_remove(&next, 1, &["x", "b", "x"], 1).is_empty());
        assert_eq!(rows_to_remove(&next, 1, &["x", "x", "b"], 1), [1]);
        // The queued song above it started meanwhile.
        assert_eq!(rows_to_remove(&next, 1, &["x", "b"], 0), [0]);
        // Nor does a queued row that has started take the playlist's.
        let queued = [(0, "x".to_string())];
        assert!(rows_to_remove(&queued, 1, &["x", "b"], 0).is_empty());
    }

    #[test]
    fn removing_takes_one_occurrence_from_either_section() {
        let mut queue = Queue::new(vec!["a", "b", "same", "c", "same"], 0).unwrap();
        queue.repeat = Repeat::Context;
        queue.add("q1");
        queue.add("same");
        queue.add("q2");
        // A queued copy: the context's copies of the song stay.
        assert!(queue.remove(1));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["q1", "q2", "b", "same", "c", "same"]
        );
        // The second context copy, by position.
        assert!(queue.remove(5));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["q1", "q2", "b", "same", "c"]
        );
        assert!(!queue.remove(5), "past the end changes nothing");
        // The removed row stays out when the context repeats.
        for _ in 0..5 {
            assert!(queue.advance(true));
        }
        assert_eq!(queue.current(), &"c");
        assert!(queue.advance(true));
        assert_eq!(queue.current(), &"a");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["b", "same", "c"]
        );
    }

    #[test]
    fn a_shortened_context_never_frees_a_slot_it_still_plays() {
        let mut queue = Queue::new((0..6).collect(), 0).unwrap();
        queue.repeat = Repeat::Context;
        assert!(queue.remove(0));
        // Long enough for every context slot to expire from history.
        for _ in 0..(HISTORY_LIMIT * 3) {
            assert!(queue.advance(true));
            let _ = queue.current();
            assert!(queue.upcoming().count() < 6);
        }
        assert!(
            queue.reorder(vec![0, 5, 2, 3, 4]),
            "song 1 left the context"
        );
    }

    #[test]
    fn queue_jump_keeps_the_shuffled_tail_order() {
        let mut queue = Queue::new(vec![0, 1, 2, 3, 4], 0).unwrap();
        assert!(queue.reorder(vec![0, 3, 1, 4, 2]));
        assert!(queue.jump(1));
        assert_eq!(queue.current(), &1);
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), [4, 2]);
    }

    #[test]
    fn replacing_context_moves_pending_manual_occurrences_only() {
        let mut old = Queue::new(vec!["old", "tail"], 0).unwrap();
        old.add("consumed");
        old.add("same");
        old.add("same");
        assert!(old.advance(false));
        assert_eq!(old.into_manual(), ["same", "same"]);
    }

    #[test]
    fn long_running_repeat_and_manual_additions_have_bounded_storage() {
        let mut queue = Queue::new(vec!["context".to_string()], 0).unwrap();
        queue.repeat = Repeat::Context;
        for index in 0..10000 {
            queue.add(format!("manual {index}"));
            assert!(queue.advance(true));
            assert_eq!(queue.current(), &format!("manual {index}"));
        }
        assert_eq!(queue.history.len(), HISTORY_LIMIT);
        assert!(queue.items.len() <= HISTORY_LIMIT + 3);
        assert!(queue.items.iter().filter(|item| item.is_some()).count() <= HISTORY_LIMIT + 2);
        assert!(queue.previous());
        assert_eq!(queue.current(), "manual 9998");
        assert!(queue.advance(false));
        assert_eq!(queue.current(), "manual 9999");
        for _ in 0..10000 {
            assert!(queue.advance(true));
        }
        assert_eq!(queue.history.len(), HISTORY_LIMIT);
        assert_eq!(queue.items.iter().filter(|item| item.is_some()).count(), 1);
    }

    #[test]
    fn repeated_uris_remain_separate_occurrences() {
        let mut queue = Queue::new(vec!["spotify:a", "local:b", "spotify:a"], 0).unwrap();
        assert!(queue.advance(true));
        assert_eq!(*queue.current(), "local:b");
        assert!(queue.advance(true));
        assert_eq!(*queue.current(), "spotify:a");
        assert!(!queue.advance(true));
    }

    #[test]
    fn manual_duplicates_precede_the_remaining_context() {
        let mut queue = Queue::new(vec!["a", "b"], 0).unwrap();
        queue.add("c");
        queue.add("c");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["c", "c", "b"]
        );
        for expected in ["c", "c", "b"] {
            assert!(queue.advance(true));
            assert_eq!(*queue.current(), expected);
        }
        assert!(!queue.advance(true));
    }

    #[test]
    fn repeat_track_does_not_trap_explicit_next() {
        let mut queue = Queue::new(vec!["a", "b"], 0).unwrap();
        queue.repeat = Repeat::Track;
        assert!(queue.advance(true));
        assert_eq!(*queue.current(), "a");
        assert!(queue.advance(false));
        assert_eq!(*queue.current(), "b");
    }

    #[test]
    fn previous_returns_through_manual_tracks_without_losing_context() {
        let mut queue = Queue::new(vec!["a", "b", "c"], 0).unwrap();
        queue.add("x");
        queue.advance(false);
        queue.advance(false);
        assert_eq!(*queue.current(), "b");
        assert!(queue.previous());
        assert_eq!(*queue.current(), "x");
        assert!(queue.previous());
        assert_eq!(*queue.current(), "a");
        for expected in ["x", "b", "c"] {
            assert!(queue.advance(false));
            assert_eq!(*queue.current(), expected);
        }
    }

    #[test]
    fn repeat_context_wraps_and_invalid_shuffle_is_atomic() {
        let mut queue = Queue::new(vec!["a", "b", "c"], 2).unwrap();
        queue.repeat = Repeat::Context;
        assert!(queue.advance(true));
        assert_eq!(*queue.current(), "a");
        assert!(!queue.reorder(vec![0, 0, 2]));
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), ["b", "c"]);
        assert!(queue.reorder(vec![0, 2, 1]));
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), ["c", "b"]);
    }

    #[test]
    fn previous_from_selected_offset_preserves_the_forward_path() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 2).unwrap();
        assert!(queue.previous());
        assert_eq!(*queue.current(), "b");
        assert!(queue.previous());
        assert_eq!(*queue.current(), "a");
        assert!(!queue.previous());
        for expected in ["b", "c", "d"] {
            assert!(queue.advance(false));
            assert_eq!(*queue.current(), expected);
        }
        assert!(!queue.advance(false));
    }

    #[test]
    fn remembered_songs_lead_the_shuffled_tail_once_each() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d", "b"], 0).unwrap();
        assert!(queue.reorder(vec![0, 4, 3, 2, 1]));
        assert!(queue.put_first(&["c", "x", "b", "b"], |item, want| item == want));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["c", "b", "b", "d"]
        );
    }

    #[test]
    fn item_reads_held_occurrences_only() {
        let queue = Queue::new(vec!["a", "b"], 0).unwrap();
        assert_eq!(queue.item(1), Some(&"b"));
        assert_eq!(queue.item(9), None);
    }

    #[test]
    fn previous_then_a_shuffle_change_plays_the_interrupted_song_once() {
        let mut queue = Queue::new(vec![0, 1, 2], 0).unwrap();
        assert!(queue.advance(false));
        assert!(queue.advance(false));
        assert!(queue.previous());
        assert_eq!(*queue.current(), 1);
        assert!(queue.reorder(vec![0, 1, 2]));
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn play_at_keeps_queued_songs_ahead_and_previous_returns() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d"], 0).unwrap();
        queue.add("x");
        // The player moved on to `b` without the queued song.
        assert!(queue.play_at(1));
        assert_eq!(queue.current(), &"b");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["x", "c", "d"]
        );
        assert!(queue.play_at(0));
        assert_eq!(queue.current(), &"x");
        assert_eq!(queue.upcoming().copied().collect::<Vec<_>>(), ["c", "d"]);
        assert!(!queue.play_at(5));
        assert!(queue.previous());
        assert_eq!(queue.current(), &"b");
    }

    #[test]
    fn a_reorder_while_a_queued_song_plays_keeps_the_whole_context() {
        let mut queue = Queue::new(vec!["a", "b", "c", "d", "e"], 1).unwrap();
        queue.add("x");
        assert!(queue.advance(false));
        assert_eq!(queue.current(), &"x");
        // The anchor is the last context song heard, and leads the order.
        assert_eq!(queue.anchor(), 1);
        assert!(queue.reorder(vec![1, 4, 0, 3, 2]));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["e", "a", "d", "c"]
        );
    }

    #[test]
    fn shuffle_during_manual_track_keeps_manual_priority() {
        let mut queue = Queue::new(vec!["a", "b", "c"], 0).unwrap();
        queue.add("x");
        queue.add("y");
        queue.advance(false);
        assert!(queue.reorder(vec![0, 2, 1]));
        assert_eq!(*queue.current(), "x");
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["y", "c", "b"]
        );
        for expected in ["y", "c", "b"] {
            assert!(queue.advance(false));
            assert_eq!(*queue.current(), expected);
        }
    }

    #[test]
    fn a_queued_copy_moves_within_the_manual_rows_only() {
        let mut queue = Queue::new(vec!["a", "b"], 0).unwrap();
        queue.add("x");
        queue.add("y");
        queue.add("z");
        assert!(queue.move_manual(2, 0));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["z", "x", "y", "b"]
        );
        assert!(queue.move_manual(0, 3));
        assert_eq!(
            queue.upcoming().copied().collect::<Vec<_>>(),
            ["x", "y", "z", "b"]
        );
        // Its own edges, or past the manual rows, move nothing.
        assert!(!queue.move_manual(1, 1));
        assert!(!queue.move_manual(1, 2));
        assert!(!queue.move_manual(0, 4));
        assert!(!queue.move_manual(3, 0));
    }
}
