//! 第一章的命令行真人试玩。画面只取自本人的局部观测、笔记与亲历的事件。

use emergence_runtime::core::AgentId;
use emergence_runtime::core::staged::Menu;
use emergence_runtime::core::village::{
    FULL, GOODS, Note, PRODUCE, Reply, STAGE_ACT, STAGE_GIVE, STAGE_REPLY, VISIT, View,
    VillageEvent, WAIT,
};
use emergence_runtime::study::playtest::Goal;
use emergence_runtime::study::seat::Seat;
use emergence_runtime::study::{StudyConfig, WorldParams};
use emergence_runtime::{Result, RuntimeError};
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "输入选项前的数字；n 看笔记，b 重选本轮，h 看帮助，q 结束";

pub fn run(config: &Path, seed: Option<u64>, goal: Goal) -> Result<()> {
    let config = StudyConfig::load(config)?;
    if !matches!(config.world, WorldParams::Village(_)) {
        return Err(RuntimeError::Config("目前只有 C1 场景可以试玩".into()));
    }
    // 避开调试与报告用的小编号
    let clock = || SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let seed = seed.unwrap_or_else(|| 1000 + (clock() % 1_000_000) as u64);
    println!("村子 {seed} 正在过日子，请稍等几秒……");
    let mut seat = Seat::open(&config, seed)?;
    game(&mut seat, goal, seed, &mut io::stdin().lock(), &mut io::stdout().lock())
}

fn broken(source: io::Error) -> RuntimeError {
    RuntimeError::Io { context: "读写终端".into(), source }
}

fn good(g: u8) -> &'static str {
    GOODS[usize::from(g)]
}

fn person(id: AgentId) -> String {
    format!("{}号", id.0)
}

fn goods(mask: u8) -> String {
    let list: Vec<&str> = (0..4).filter(|g| mask >> g & 1 == 1).map(good).collect();
    list.join("、")
}

/// 某人展示的物品。
fn shown(mask: u8) -> String {
    if mask == 0 { "空手".into() } else { format!("手上有{}", goods(mask)) }
}

/// 笔记的一句话；没有往来时为空。
fn memo(n: &Note) -> String {
    let mut parts = Vec::new();
    if n.wanted > 0 {
        parts.push(format!("要过{}", goods(n.wanted)));
    }
    if n.refused > 0 {
        parts.push(format!("不要{}", goods(n.refused)));
    }
    if n.deals > 0 {
        parts.push(format!("成交 {} 次", n.deals));
    }
    if n.misses > 0 {
        parts.push(format!("连续 {} 次没谈成", n.misses));
    }
    parts.join("，")
}

fn hint(n: &Note) -> String {
    let memo = memo(n);
    if memo.is_empty() { "没打过交道".into() } else { memo }
}

fn label(v: &View, stage: u8, prefix: &[u8], choice: u8) -> String {
    match stage {
        STAGE_REPLY if choice == 0 => "都不答应".into(),
        STAGE_REPLY => {
            let o = &v.visitors[usize::from(choice) - 1];
            let cost = if v.reply_costs_round { "（用掉本轮）" } else { "" };
            format!(
                "答应{}：收下{}，给出{}{cost}〔{}〕",
                person(o.person.id),
                good(o.give),
                good(o.ask),
                hint(&o.person.note)
            )
        }
        STAGE_ACT => match choice {
            WAIT => "等一轮".into(),
            PRODUCE => format!("生产一件{}", good(v.supply)),
            c => {
                let p = &v.people[usize::from(c - VISIT)];
                format!("去找{}，{}〔{}〕", person(p.id), shown(p.shows), hint(&p.note))
            }
        },
        STAGE_GIVE => format!("拿{}去换", good(choice)),
        _ => format!("用{}换他的{}", good(prefix[2]), good(choice)),
    }
}

fn question(stage: u8) -> &'static str {
    match stage {
        STAGE_REPLY => "有人上门：",
        STAGE_ACT => "这一轮做什么？",
        STAGE_GIVE => "给他什么？",
        _ => "要他的什么？",
    }
}

fn story(e: &VillageEvent, me: AgentId) -> String {
    match e {
        VillageEvent::Proposed(p) => {
            let (to, give, ask) = (person(p.to), good(p.give), good(p.ask));
            format!("你向{to}提出用{give}换{ask}，下一轮有答复")
        }
        VillageEvent::Answered { proposal: p, reply } if p.from == me => {
            let (to, give, ask) = (person(p.to), good(p.give), good(p.ask));
            match reply {
                Reply::Accepted => format!("{to}答应了：你用{give}换到{ask}"),
                Reply::Declined => format!("{to}没答应用{ask}换你的{give}"),
                Reply::Missed => format!("{to}没顾上你，或{ask}已经没了"),
                Reply::Conflict => format!("{to}答应了，但东西已先换给别人"),
            }
        }
        VillageEvent::Answered { proposal: p, reply } => {
            let (from, give, ask) = (person(p.from), good(p.give), good(p.ask));
            match reply {
                Reply::Accepted => format!("你答应了{from}：给出{ask}，收下{give}"),
                Reply::Declined => format!("你没答应{from}用{give}换{ask}"),
                Reply::Missed => format!("{from}想用{give}换你的{ask}，没谈上"),
                Reply::Conflict => format!("你答应了{from}，但东西已先换给别人"),
            }
        }
        VillageEvent::Produced { good: g, .. } => format!("你生产了一件{}", good(*g)),
        VillageEvent::Ate { .. } => "你吃上了一餐".into(),
        VillageEvent::Failed { .. } => "东西或空位变了，这一轮没做成".into(),
        VillageEvent::Replaced { .. } => "这个位置换了新来者".into(),
    }
}

fn intro(seat: &Seat, goal: Goal, seed: u64) -> String {
    let v = seat.view();
    format!(
        "\n== 第一位商人（村子 {seed}）==\n\
         你是新来的{}，会生产{}，想吃{}。目标：{} 轮内吃到 {} 次。\n\
         · 每轮饱足减 1，手上有{}且不会吃撑时自动吃掉，饱足加 {}。\n\
         · 最多带 2 件。提议要到下一轮才有答复。\n\
         · 没人会告诉你他想要什么，只能从他要过和拒过的东西里猜。别人也会记住你。\n{HELP}\n",
        person(seat.me()),
        good(v.supply),
        good(v.target),
        goal.rounds,
        goal.meals,
        good(v.target),
        seat.meal(),
    )
    .replace("最多带 2 件", &format!("最多带 {} 件", v.free + held(&v)))
}

fn held(v: &View) -> usize {
    v.goods.iter().map(|n| usize::from(*n)).sum()
}

fn status(v: &View) -> String {
    let bag: Vec<&str> =
        (0..4u8).flat_map(|g| (0..v.goods[usize::from(g)]).map(move |_| good(g))).collect();
    let bag = if bag.is_empty() { "空".into() } else { bag.join("、") };
    let full = "█".repeat(v.satiety as usize) + &"░".repeat((FULL - v.satiety) as usize);
    format!("饱足 {full} {}/{FULL}　背包：{bag}（还能放 {} 件）", v.satiety, v.free)
}

fn notebook(v: &View) -> String {
    let lines: Vec<String> = v
        .notes
        .iter()
        .map(|(id, n)| format!("  {}：上次见时{}；{}", person(*id), shown(n.had), hint(n)))
        .collect();
    if lines.is_empty() { "  笔记还是空的".into() } else { lines.join("\n") }
}

enum Answer {
    Pick(u8),
    Back,
    Quit,
}

fn ask(
    v: &View,
    menu: &Menu,
    prefix: &[u8],
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Answer> {
    writeln!(out, "{}", question(menu.stage))?;
    for (i, o) in menu.options.iter().enumerate() {
        writeln!(out, "  {}  {}", i + 1, label(v, menu.stage, prefix, o.choice))?;
    }
    if menu.stage == STAGE_ACT {
        for (p, k) in v.people.iter().zip(VISIT..) {
            if menu.options.iter().all(|o| o.choice != k) {
                writeln!(out, "  -  {}也在，{}，眼下没什么可换", person(p.id), shown(p.shows))?;
            }
        }
    }
    loop {
        write!(out, "> ")?;
        out.flush()?;
        let mut line = Vec::new();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(Answer::Quit);
        }
        let line = String::from_utf8_lossy(&line);
        match line.trim() {
            "q" => return Ok(Answer::Quit),
            "b" => return Ok(Answer::Back),
            "n" => writeln!(out, "{}", notebook(v))?,
            "h" => writeln!(out, "{HELP}")?,
            other => {
                let pick = other.parse::<usize>().ok().and_then(|k| k.checked_sub(1));
                match pick.and_then(|k| menu.options.get(k)) {
                    Some(o) => return Ok(Answer::Pick(o.choice)),
                    None => writeln!(out, "请输入 1～{}，或 n、b、h、q", menu.options.len())?,
                }
            }
        }
    }
}

/// 问完一轮的全部选择；玩家要求结束时返回空。
fn choose(
    seat: &Seat,
    v: &View,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Option<Vec<u8>>> {
    let mut plan = Vec::new();
    while let Some(menu) = seat.menu(v, &plan) {
        if let [only] = menu.options[..] {
            // 没得选时替他选好，但要说清楚；没人上门不必提
            if menu.stage != STAGE_REPLY {
                writeln!(out, "  （只能{}）", label(v, menu.stage, &plan, only.choice))?;
            }
            plan.push(only.choice);
            continue;
        }
        match ask(v, &menu, &plan, input, out)? {
            Answer::Pick(c) => plan.push(c),
            Answer::Back => plan.clear(),
            Answer::Quit => return Ok(None),
        }
    }
    Ok(Some(plan))
}

fn game(
    seat: &mut Seat,
    goal: Goal,
    seed: u64,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    writeln!(out, "{}", intro(seat, goal, seed)).map_err(broken)?;
    let (mut meals, mut played) = (0, 0);
    while played < goal.rounds {
        let v = seat.view();
        writeln!(out, "── 第 {}/{} 轮　已吃 {meals}/{} 次", played + 1, goal.rounds, goal.meals)
            .and_then(|()| writeln!(out, "{}", status(&v)))
            .map_err(broken)?;
        let Some(plan) = choose(seat, &v, input, out).map_err(broken)? else { break };
        for e in seat.play(plan)? {
            meals += u32::from(matches!(e, VillageEvent::Ate { .. }));
            writeln!(out, "  · {}", story(&e, seat.me())).map_err(broken)?;
        }
        played += 1;
        writeln!(out).map_err(broken)?;
    }
    if played == 0 {
        return writeln!(out, "\n没有开始，下次见。").map_err(broken);
    }
    let result = match (meals >= goal.meals, played == goal.rounds) {
        (true, _) => "达标！",
        (false, true) => "没有达标。",
        (false, false) => "提前结束。",
    };
    writeln!(out, "\n== {result}你在 {played} 轮里吃到 {meals} 次 ==").map_err(broken)?;
    let rivals = seat.rivals(Goal { rounds: played, ..goal })?;
    let rivals: Vec<String> = rivals.iter().map(|(who, n)| format!("{who} {n}")).collect();
    writeln!(out, "同一开局、同样轮数，电脑玩法各吃到：{}", rivals.join("，")).map_err(broken)?;
    writeln!(out, "想重玩这一局：加 --seed {seed}").map_err(broken)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seat() -> Seat {
        let path = format!("{}/../../config/c1.toml", env!("CARGO_MANIFEST_DIR"));
        let mut c = StudyConfig::load(path.as_ref()).unwrap();
        c.experiment.training_ticks = 600;
        Seat::open(&c, 5).unwrap()
    }

    fn play(input: &str, rounds: u64) -> String {
        let mut out = Vec::new();
        let goal = Goal { rounds, meals: 1, games: 1 };
        game(&mut seat(), goal, 5, &mut input.as_bytes(), &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn whole_game_reaches_the_end() {
        // 无论停在哪一级，1 和 2 总是有效选项
        let text = play(&"2\n1\n2\n".repeat(200), 30);
        assert!(text.contains("第 30/30 轮"));
        assert!(text.contains("你在 30 轮里"));
        assert!(!text.contains("请输入"));
    }

    #[test]
    fn bad_input_asks_again_without_spending_the_round() {
        let text = play("\nx\n0\n99\n-1\nn\nh\nb\nq\n", 30);
        assert_eq!(text.matches("请输入").count(), 5);
        assert!(text.contains("笔记还是空的"));
        assert!(!text.contains("第 2/30 轮"));
        assert!(text.contains("没有开始"));
    }

    #[test]
    fn end_of_input_finishes_quietly() {
        assert!(play("", 30).contains("没有开始"));
    }
}
