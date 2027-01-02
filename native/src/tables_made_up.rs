//! Tables in the made-up world (`--tables`): Wren answered with two small ones, Sedge with one
//! wider than the window, and Moss with one of a thousand rows.

use crate::fixture::Fixture;
use serde_json::json;

const TWO: &str = "Here is what the two orchards sold.\n\n\
| Tree | Baskets | Price | Note |\n| --- | ---: | ---: | --- |\n\
| Pear | 120 | $3.50 | **Best** week in September |\n\
| Apple | 1,040 | $2.10 | See [the notes](notes/apples.md) |\n\
| Plum | 18 | -$0.40 | Sold at a loss |\n\
| Quince | – | – | None picked |\n\n\
And who picked them:\n\n\
| Picker | Days |\n| --- | ---: |\n| Ánh | 12 |\n| Bình | 9 |\n| Đào | 15 |\n\n\
Tell me if you want them by week.";

fn wide() -> String {
    let titles = [
        "Orchard",
        "Town",
        "Variety",
        "Planted",
        "Trees",
        "Baskets",
        "Price",
        "Share",
        "Soil",
        "What the picker wrote",
        "Next visit",
        "Kept by",
    ];
    let rows = [
        "| Hill | Đà Lạt | Conference | 1998 | 240 | 1,120 | $3.50 | 41% | Clay | The fruit on the south side was ripe two weeks before the rest, so pick there first | 3 March | Ánh |",
        "| River | Huế | Bartlett | 2004 | 90 | 310 | $2.80 | 11% | Sand | Two trees fell in the storm | 9 March | Bình |",
        "| Mill | Hội An | Comice | 2011 | 400 | 980 | $4.10 | 36% | Loam | Fine | 12 March | Đào |",
        "| Gate | Sa Pa | Anjou | 2019 | 130 | 330 | $3.05 | 12% | Loam | Young trees, little fruit | 20 March | Em |",
    ];
    format!(
        "All four orchards, side by side:\n\n| {} |\n|{}\n{}\n",
        titles.join(" | "),
        " --- |".repeat(titles.len()),
        rows.join("\n")
    )
}

/// A table of `rows` rows and eight columns.
pub fn long(rows: usize) -> String {
    let mut text = String::from(
        "Every basket of the season:\n\n\
         | Basket | Tree | Weight | Price | Picker | Row | Day | Note |\n\
         | --- | --- | ---: | ---: | --- | ---: | --- | --- |\n",
    );
    let trees = ["Pear", "Apple", "Plum", "Quince", "Cherry"];
    let pickers = ["Ánh", "Bình", "Đào", "Em"];
    for i in 0..rows {
        text.push_str(&format!(
            "| B-{i:04} | {} | {}.{} | ${}.{:02} | {} | {} | {} March | {} |\n",
            trees[i * 7 % 5],
            4 + i * 13 % 9,
            i % 10,
            1 + i * 11 % 6,
            i * 37 % 100,
            pickers[i * 3 % 4],
            1 + i * 17 % 48,
            1 + i % 31,
            if i % 9 == 0 { "Some bruises" } else { "" },
        ));
    }
    text
}

pub fn install(service: &Fixture) {
    let talks = [
        ("b5", "What did we sell?", TWO.to_owned()),
        ("b6", "Put the orchards side by side.", wide()),
        ("b4", "List every basket.", long(1000)),
    ];
    service.change(|data| {
        for (bot, ask, answer) in talks {
            let mut entries = vec![
                json!({"type": "prompt", "nonce": bot, "text": ask}),
                json!({"type": "turn_start", "nonce": bot}),
                json!({"type": "text", "delta": answer}),
                json!({"type": "turn_end", "reason": "done"}),
            ];
            // A reply that is not the last has its buttons only while it is pointed at.
            if bot == "b5" {
                entries.extend([
                    json!({"type": "prompt", "nonce": "thanks", "text": "Thanks."}),
                    json!({"type": "turn_start", "nonce": "thanks"}),
                    json!({"type": "text", "delta": "Any time."}),
                    json!({"type": "turn_end", "reason": "done"}),
                ]);
            }
            let rows = crate::fixture::numbered(entries, crate::app::picture_now());
            data.transcripts.insert(bot.into(), rows);
        }
    });
}
