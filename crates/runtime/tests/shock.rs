use emergence_runtime::study::{StudyConfig, shock};

fn config() -> StudyConfig {
    let path = format!("{}/../../config/m5.toml", env!("CARGO_MANIFEST_DIR"));
    let mut c = StudyConfig::load(path.as_ref()).unwrap();
    c.experiment.training_ticks = 300;
    c
}

#[test]
fn comparison_is_reproducible_and_complete() {
    let first = shock::run(&config(), &[0, 1], 3).unwrap();
    assert!(first == shock::run(&config(), &[0, 1], 3).unwrap());
    assert_eq!(
        first.effects.len(),
        shock::COMPARISONS.len() * shock::ENDS.len() * shock::METRICS.len()
    );
    // 补种之前，两支世界必须完全相同；之后才分开
    for e in first.effects.iter().filter(|e| e.shock == "枯后补种，对比一直枯着") {
        if e.until <= shock::REPLANT {
            assert_eq!(e.change.mean, 0.0);
        }
    }
    let back = |e: &&shock::Effect| {
        e.shock == "枯后补种，对比一直枯着" && e.until == 1200 && e.metric == "食物充足度"
    };
    assert!(first.effects.iter().find(back).unwrap().change.mean != 0.0);
    // 发出的工具必然带来更多用工具的采集，否则改动没有真正进入世界
    let tooled = first
        .effects
        .iter()
        .find(|e| e.shock == "投放工具" && e.metric == "每百人·时段用工具采集" && e.until == 60);
    assert!(tooled.unwrap().change.mean > 0.0);
    assert!(shock::run(&config(), &[0], 1).is_err());
}
