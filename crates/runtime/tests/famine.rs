use emergence_runtime::study::{StudyConfig, famine};

#[test]
fn famine_is_reproducible_and_keeps_its_rules() {
    let path = format!("{}/../../config/m5.toml", env!("CARGO_MANIFEST_DIR"));
    let mut c = StudyConfig::load(path.as_ref()).unwrap();
    c.experiment.training_ticks = 300;
    let r = famine::run(&c, &[0, 1], 2, 3, None).unwrap();
    assert!(r == famine::run(&c, &[0, 1], 2, 3, None).unwrap());
    assert_eq!(r.entries.len(), 16);
    let used = |label: &str| r.entries.iter().find(|e| e.label == label).unwrap().used;
    assert_eq!(used("不种"), 0.0);
    // 不缺粮时可以留着种子，其余两种时机总会用完
    for e in &r.entries[1..] {
        assert!(e.label.ends_with("缺粮再种") && e.used <= 3.0 || e.used == 3.0, "{}", e.label);
    }
    assert!(famine::run(&c, &[], 2, 3, None).is_err());
    assert!(famine::run(&c, &[0], 2, 0, None).is_err());
}
