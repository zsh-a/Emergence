use emergence_core::society::*;
use emergence_core::staged::StagedEnvironment;

fn world() -> Society {
    let p = SocietyParams {
        agents: 24,
        size: 16,
        speed: 2,
        regional: true,
        decay: 300,
        regrow: 1,
        trade: true,
        max_quantity: 4,
        reply_costs_tick: true,
        joint: true,
        team_advantage: true,
        pool: true,
        pool_term: 0,
        retain: true,
        share_tools: true,
    };
    Society::new(p, 3).unwrap()
}

fn rest(w: &mut Society) {
    w.settle(7, &vec![vec![0, REST]; 24]).unwrap();
    w.audit().unwrap();
}

fn count(w: &Society, good: usize) -> usize {
    w.sites().iter().filter(|s| usize::from(s.good) == good).count()
}

#[test]
fn blight_removes_one_field_for_good() {
    let (calm, mut w) = (world(), world());
    let gone = w.shock(Shock::Blight);
    assert!(gone.len() >= 3);
    assert_eq!(count(&w, FOOD) + gone.len(), count(&calm, FOOD));
    for good in [WOOD, STONE, IRON] {
        assert_eq!(count(&w, good), count(&calm, good));
    }
    rest(&mut w);
    assert!(w.sites().iter().all(|s| !gone.contains(&s.pos)));
}

#[test]
fn tools_are_booked_and_respect_capacity() {
    let mut w = world();
    for i in 0..18 {
        w.endow(i, [CAPACITY, 0, 0, 0, 0]);
    }
    w.shock(Shock::Tools);
    let got: Vec<u32> = w.residents().iter().map(|r| r.stock[TOOL]).collect();
    // 只有六人还拿得下
    assert_eq!((got[..18].iter().sum::<u32>(), got[18..].iter().sum::<u32>()), (0, 6));
    rest(&mut w);
}

#[test]
fn new_iron_takes_vacant_tiles() {
    let (calm, mut w) = (world(), world());
    let added = w.shock(Shock::Iron);
    assert_eq!(count(&w, IRON), count(&calm, IRON) + 4);
    assert!(added.iter().all(|p| calm.sites().iter().all(|s| s.pos != *p)));
    rest(&mut w);
}

#[test]
fn sown_fields_match_the_blighted_one_and_can_be_restored() {
    let calm = world();
    let mut w = world();
    let gone = w.shock(Shock::Blight);
    w.open(FOOD, &gone);
    assert_eq!(count(&w, FOOD), count(&calm, FOOD));
    for shock in [Shock::Sow, Shock::Relief] {
        let mut w = world();
        // 让一处的人挨饿，新麦田应当落在他们附近
        let spot = w.residents()[0].pos;
        w.residents_mut()[0].needs[FOOD] = 0;
        let added = w.shock(shock);
        assert_eq!(added.len(), gone.len());
        assert_eq!(count(&w, FOOD), count(&calm, FOOD) + gone.len());
        assert!(added.iter().all(|p| calm.sites().iter().all(|s| s.pos != *p)));
        if shock == Shock::Relief {
            assert!(added.iter().any(|p| distance(*p, spot) <= 4));
        }
        rest(&mut w);
    }
}

#[test]
fn the_neediest_place_is_far_from_wheat_and_near_people() {
    let mut w = world();
    for r in w.residents_mut() {
        r.pos = [15, 15];
    }
    let near = |w: &Society| {
        let food = w.sites().iter().filter(|s| usize::from(s.good) == FOOD);
        food.map(|s| distance(s.pos, [15, 15])).min().unwrap()
    };
    assert!(near(&w) > 0);
    assert_eq!(w.neediest(), [15, 15]);
}

#[test]
fn losing_a_field_only_lengthens_the_walk_of_its_dependents() {
    let w = world();
    let all: Vec<_> =
        w.sites().iter().filter(|s| usize::from(s.good) == FOOD).map(|s| s.pos).collect();
    assert_eq!(w.dependents(&[]), 0);
    assert_eq!(w.dependents(&all), w.residents().len());
    for &p in &all {
        let gone = w.field(p);
        let (now, then) = (w.strain(&[], &[]), w.strain(&gone, &[]));
        assert_eq!(then > now, w.dependents(&gone) > 0);
        // 原地补种后与没枯过一样
        assert_eq!(w.strain(&gone, &gone), now);
    }
}
