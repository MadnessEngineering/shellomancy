use super::*;

const MINUTE: Duration = Duration::from_secs(60);

fn lone(tab: EntityId) -> TabUnit {
    TabUnit {
        pinned: false,
        tabs: vec![tab],
    }
}

fn ordered(recency: &TabRecency, tabs: &[EntityId], now: Instant) -> Vec<EntityId> {
    let units: Vec<TabUnit> = tabs.iter().copied().map(lone).collect();
    recency
        .order(&units, now)
        .into_iter()
        .map(|index| tabs[index])
        .collect()
}

#[test]
fn the_next_tab_to_act_lines_up_behind_the_front_not_ahead_of_it() {
    let [a, b, c, terminal] = [(); 4].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();

    // c acts first and moves to the front; a never ran Claude.
    recency.note(c, terminal, true, start);
    recency.note(c, terminal, false, start + MINUTE);
    assert_eq!(ordered(&recency, &[a, b, c], start + MINUTE), [c, a, b]);

    // b acts after c stopped: it becomes number 2, it doesn't bump c.
    recency.note(b, terminal, true, start + 2 * MINUTE);
    assert_eq!(ordered(&recency, &[c, a, b], start + 2 * MINUTE), [c, b, a]);

    // c acting again keeps its place.
    recency.note(c, terminal, true, start + 3 * MINUTE);
    assert_eq!(ordered(&recency, &[c, b, a], start + 3 * MINUTE), [c, b, a]);
}

#[test]
fn a_tab_drops_back_only_after_thirty_idle_minutes() {
    let [a, b, terminal] = [(); 3].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(a, terminal, false, start);
    recency.note(b, terminal, true, start + MINUTE);

    let almost = start + IDLE_BEFORE_DROP - Duration::from_secs(1);
    assert_eq!(ordered(&recency, &[a, b], almost), [a, b]);
    assert_eq!(
        recency.next_drop(almost),
        Some(Duration::from_secs(1)),
        "only a is idle; b is mid-turn"
    );

    // a has been idle 30 minutes; b is still working, so b takes the top.
    let after = start + IDLE_BEFORE_DROP;
    assert_eq!(ordered(&recency, &[a, b], after), [b, a]);
    assert_eq!(recency.next_drop(after), None);
}

#[test]
fn a_long_turn_keeps_its_tab_at_the_front() {
    let [a, b, terminal] = [(); 3].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(a, terminal, true, start);
    recency.note(b, terminal, false, start + MINUTE);
    assert_eq!(
        ordered(&recency, &[b, a], start + 2 * IDLE_BEFORE_DROP),
        [a, b],
        "a is still mid-turn; b went idle and dropped behind it"
    );
}

#[test]
fn behind_the_front_tabs_sort_newest_first_and_a_return_rejoins_at_the_back() {
    let [a, b, c, terminal] = [(); 4].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(a, terminal, false, start);
    recency.note(b, terminal, false, start + MINUTE);
    recency.note(c, terminal, false, start + 2 * MINUTE);

    let later = start + 2 * IDLE_BEFORE_DROP;
    assert_eq!(ordered(&recency, &[a, b, c], later), [c, b, a]);

    // a comes back: it joins the (empty) front again.
    recency.note(a, terminal, true, later);
    assert_eq!(ordered(&recency, &[c, b, a], later), [a, c, b]);
}

#[test]
fn an_ended_session_starts_its_idle_clock() {
    let [a, b, terminal] = [(); 3].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(a, terminal, true, start);
    recency.note(b, terminal, false, start + MINUTE);
    let ended = start + IDLE_BEFORE_DROP;
    recency.end(a, terminal, ended);
    assert_eq!(
        recency.next_drop(ended),
        Some(MINUTE),
        "b drops first; a's clock only just started"
    );
    recency.retain_tabs(&HashSet::from([a]));
    assert_eq!(recency.next_drop(ended), Some(IDLE_BEFORE_DROP));
    recency.note(b, terminal, false, start + MINUTE);
    assert_eq!(
        ordered(&recency, &[a, b], ended + IDLE_BEFORE_DROP),
        [a, b],
        "both idle now; a acted last"
    );
}

#[test]
fn pinned_units_stay_first_and_groups_rank_by_their_members() {
    let [pinned, solo, grouped_1, grouped_2, terminal] = [(); 5].map(|_| EntityId::new());
    let start = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(solo, terminal, true, start);
    recency.note(grouped_2, terminal, true, start + MINUTE);
    recency.note(pinned, terminal, true, start + 2 * MINUTE);

    let units = [
        TabUnit {
            pinned: false,
            tabs: vec![grouped_1, grouped_2],
        },
        lone(solo),
        TabUnit {
            pinned: true,
            tabs: vec![pinned],
        },
    ];
    assert_eq!(recency.order(&units, start + 3 * MINUTE), [2, 1, 0]);
}

#[test]
fn closed_tabs_are_forgotten() {
    let [a, b, terminal] = [(); 3].map(|_| EntityId::new());
    let now = Instant::now();
    let mut recency = TabRecency::default();
    recency.note(a, terminal, false, now);
    recency.note(b, terminal, false, now);
    recency.retain_tabs(&HashSet::from([b]));
    assert_eq!(ordered(&recency, &[a, b], now), [b, a]);
}
