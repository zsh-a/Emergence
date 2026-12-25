//! 渲染 Markdown。只陈述口径与数据。

use super::batch::StudyReport;

pub fn markdown(r: &StudyReport) -> String {
    let e = &r.config.experiment;
    let mut lines = vec![
        format!("# {} 批量评估\n", r.title),
        format!(
            "- 每个条件从零训练 {} 时段 × {} 个独立种子；冻结后每种子 {} 条评估序列 × {} 时段，ε={}",
            e.training_ticks,
            r.seeds.len(),
            e.evaluation_streams,
            e.evaluation_ticks,
            e.evaluation_epsilon
        ),
        format!(
            "- 构建 {}（源码摘要 {}，{}，{}）；Burn {} / {}",
            r.build.version,
            r.build.source_digest,
            r.build.profile,
            r.build.rustc,
            r.build.burn,
            r.config.learning.backend.name()
        ),
    ];
    lines.extend(r.notes.iter().map(|n| format!("- {n}")));

    lines.push("\n## 指标（标准开局，各训练世界均值）\n".into());
    lines.push("“—”表示没有样本；括号内是有样本的世界数，全部都有时省略。\n".into());
    let names: Vec<&String> = r.series[0].seeds[0].measures.iter().map(|m| &m.name).collect();
    // 条件多于指标列可读宽度时，仍以条件为行、每 6 项指标一张表
    for chunk in names.chunks(6) {
        let head: Vec<&str> = chunk.iter().map(|n| n.as_str()).collect();
        lines.push(format!("| 条件 | {} |", head.join(" | ")));
        lines.push(format!("|---|{}", "---:|".repeat(chunk.len())));
        for s in &r.series {
            let cells: Vec<String> = chunk
                .iter()
                .map(|n| match s.mean(n) {
                    (None, _) => "—".into(),
                    (Some(v), k) if k == r.seeds.len() => format!("{v:.4}"),
                    (Some(v), k) => format!("{v:.4}（{k}）"),
                })
                .collect();
            lines.push(format!("| {} | {} |", s.label, cells.join(" | ")));
        }
        lines.push(String::new());
    }

    lines.push("## 配对差值（以训练世界为单位，95% bootstrap）\n".into());
    lines.push("| 比较 | 指标 | 均值 | 区间 | 世界数 | 判读 |\n|---|---|---:|---|---:|---|".into());
    for c in &r.contrasts {
        let d = &c.difference;
        let (mean, interval) = if d.worlds == 0 {
            ("—".into(), "—".into())
        } else {
            let i = d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.4}, {b:+.4}]"));
            (format!("{:+.4}", d.mean), i)
        };
        lines.push(format!(
            "| {} − {} | {} | {mean} | {interval} | {} | {} |",
            c.left,
            c.right,
            c.measure,
            d.worlds,
            d.verdict()
        ));
    }
    lines.push("\n## 个体偏离（主配置，其余人策略固定，每人每时段效用变化）\n".into());
    lines.push("| 一名居民换成 | 本人 | 区间 | 其余人 | 区间 |\n|---|---:|---|---:|---|".into());
    let span = |d: &crate::experiment::Difference| {
        d.interval.map_or("—".into(), |[a, b]| format!("[{a:+.4}, {b:+.4}]"))
    };
    for d in &r.deviations {
        let (own, others) = (&d.own_change, &d.others_change);
        lines.push(format!(
            "| {} | {:+.4} | {} | {:+.4} | {} |",
            d.label,
            own.mean,
            span(own),
            others.mean,
            span(others)
        ));
    }

    lines.push("\n## 逐种子主要指标\n".into());
    let labels: Vec<&str> = r.series.iter().map(|s| s.label.as_str()).collect();
    lines.push(format!("| 种子 | {} |", labels.join(" | ")));
    lines.push(format!("|---:|{}", "---:|".repeat(labels.len())));
    for (i, seed) in r.seeds.iter().enumerate() {
        let cells: Vec<String> = r
            .series
            .iter()
            .map(|s| s.seeds[i].measures[0].value().map_or("—".into(), |v| format!("{v:.4}")))
            .collect();
        lines.push(format!("| {seed} | {} |", cells.join(" | ")));
    }
    lines.join("\n") + "\n"
}
