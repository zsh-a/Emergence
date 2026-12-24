//! 将实验报告渲染为 Markdown。只陈述数据，不替数据下“已形成货币”之类的结论。

use crate::experiment::{Difference, Evaluation, Report, SeedResult};
use crate::metrics::Ratio;
use std::fmt::Write;

type Select = fn(&SeedResult) -> &Evaluation;

fn number(v: Option<f64>) -> String {
    v.map_or("无样本".into(), |v| format!("{v:.4}"))
}

fn difference(d: &Difference) -> String {
    let interval = d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.4}, {b:+.4}]"));
    format!("{:+.4} | {interval} | {} | {}", d.mean, d.worlds, d.verdict())
}

pub fn markdown(r: &Report) -> String {
    let mut out = String::new();
    let e = &r.config.experiment;
    let mean =
        |f: &dyn Fn(usize) -> f64| (0..r.seeds.len()).map(f).sum::<f64>() / r.seeds.len() as f64;
    let mut line = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    line(format!("# E01 批量评估｜{:?}\n", r.config.world.scenario));
    line(format!(
        "- 训练 {} 轮 × {} 个独立种子；每种子 {} 条评估序列 × {} 轮，ε={}\n\
         - 构建 {}（源码摘要 {}，{}，{}）；Burn {} / {}\n",
        e.training_rounds,
        r.seeds.len(),
        e.evaluation_streams,
        e.evaluation_rounds,
        e.evaluation_epsilon,
        r.build.version,
        r.build.source_digest,
        r.build.profile,
        r.build.rustc,
        r.build.burn,
        r.config.learning.backend.name(),
    ));

    line("## 主要指标：每人每轮消费率（冻结、标准开局）\n".into());
    line("| 条件 | 各种子均值 | 停摆序列 |\n|---|---:|---:|".into());
    let conditions: [(&str, Select); 4] = [
        ("学习后·标准开局", |s| &s.standard),
        ("学习后·继续运行", |s| &s.continued),
        ("随机基线", |s| &s.random),
        ("短视基线", |s| &s.myopic),
    ];
    let total = r.seeds.len() as u64 * e.evaluation_streams;
    for (name, get) in conditions {
        let stalled: u64 = r.seeds.iter().map(|s| get(s).stalled_streams).sum();
        let rate = mean(&|i| get(&r.seeds[i]).consumption);
        line(format!("| {name} | {rate:.4} | {stalled}/{total} |"));
    }

    line("\n## 配对差值（以训练世界为单位，95% bootstrap）\n".into());
    line("| 比较 | 均值 | 区间 | 世界数 | 判读 |\n|---|---:|---|---:|---|".into());
    line(format!("| 学习 − 随机 | {} |", difference(&r.versus_random)));
    line(format!("| 学习 − 短视 | {} |", difference(&r.versus_myopic)));
    for a in &r.ablations {
        line(format!("| 主配置 − {} | {} |", a.ablation.label(), difference(&a.difference)));
    }

    line("\n## 次要指标\n".into());
    let pool = |f: &dyn Fn(&Evaluation) -> Ratio, get: Select| {
        r.seeds.iter().fold(Ratio::default(), |mut acc, s| {
            acc.merge(f(get(s)));
            acc
        })
    };
    line("| 指标 | 学习后 | 随机基线 |\n|---|---:|---:|".into());
    let mut row = |name: String, f: &dyn Fn(&Evaluation) -> Ratio| {
        let cells = [pool(f, |s| &s.standard).text(), pool(f, |s| &s.random).text()];
        line(format!("| {name} | {} | {} |", cells[0], cells[1]));
    };
    row("中转接受率".into(), &|e| e.relay_acceptance);
    for (i, w) in r.config.windows().iter().enumerate() {
        row(format!("有效中转率（{w} 轮窗口）"), &|e| e.relay[i].effective);
        row(format!("去环后有效中转率（{w} 轮窗口）"), &|e| e.relay[i].net_effective);
    }
    for g in 0..r.config.world.groups {
        row(format!("第 {g} 组消费率"), &|e| e.group_consumption[g]);
    }
    if r.config.world.scenario == emergence_core::ScenarioKind::Cycle {
        line(
            "\n各组消费率必然几乎相等：每组的消费量等于上一组品类的补货量，存量又以人数为限。\
             这是记账恒等式，不能当作公平或协调的证据。"
                .into(),
        );
    }
    let own = mean(&|i| r.seeds[i].replacement.own_change);
    let others = mean(&|i| r.seeds[i].replacement.others_change);
    line(format!(
        "\n替换测试：把一名居民换成随机策略后，本人消费率平均变化 {own:+.4}，其余人平均变化 {others:+.4}。"
    ));

    line("\n## 逐种子结果\n".into());
    line(format!(
        "| 种子 | 学习后 | 随机 | 短视 | 去环中转率（{} 轮） | 停摆 |\n|---:|---:|---:|---:|---:|---:|",
        e.chain_window
    ));
    for s in &r.seeds {
        line(format!(
            "| {} | {:.4} | {:.4} | {:.4} | {} | {}/{} |",
            s.seed,
            s.standard.consumption,
            s.random.consumption,
            s.myopic.consumption,
            number(s.standard.net_relay(e.chain_window)),
            s.standard.stalled_streams,
            e.evaluation_streams,
        ));
    }
    let _ = write!(
        out,
        "\n单独胜过短视基线不足以证明学习：E01 循环中短视策略会停摆。\
         E01 只检验间接交换是否发生与是否习得，不检验共同媒介。\n"
    );
    out
}
