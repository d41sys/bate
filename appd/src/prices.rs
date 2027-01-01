//! What a model request cost: the published price of the model at the provider that answered it.
//! Nothing is guessed. A plan and a server on this Mac charge nothing per use; for any other
//! server, or a model not in the list, the cost is not known.
//!
//! The lists are the providers' own pages, for standard requests, read on 25 December 2026:
//! <https://platform.claude.com/docs/en/about-claude/pricing> and
//! <https://developers.openai.com/api/docs/pricing>. A provider's web search is charged per
//! search, which its `usage` does not say: it is not counted.

use proto::Tokens;

/// Dollars per billion tokens (so that every price is a whole number), for one model.
pub struct Price {
    model: &'static str,
    input: u64,
    /// Input read from the server's cache.
    cached: u64,
    output: u64,
    long: Long,
}

/// A request with more input than `over` tokens pays `input` and `output` tenths of the price.
#[derive(Clone, Copy)]
pub struct Long {
    over: u64,
    input: u64,
    output: u64,
}

const FLAT: Long = Long {
    over: u64::MAX,
    input: 10,
    output: 10,
};
const OPENAI_LONG: Long = Long {
    over: 272_000,
    input: 20,
    output: 15,
};
const HAIKU_LONG: Long = Long {
    over: 100_000,
    input: 50,
    output: 50,
};

const fn price(model: &'static str, input: u64, cached: u64, output: u64, long: Long) -> Price {
    Price {
        model,
        input,
        cached,
        output,
        long,
    }
}

static ANTHROPIC: [Price; 25] = [
    price("claude-fable-5-2", 8_000, 200, 40_000, FLAT),
    price("claude-mythos-5-2", 8_000, 200, 40_000, FLAT),
    price("claude-fable-5-1", 10_000, 250, 50_000, FLAT),
    price("claude-mythos-5-1", 10_000, 250, 50_000, FLAT),
    price("claude-fable-5", 10_000, 1_000, 50_000, FLAT),
    price("claude-mythos-5", 10_000, 1_000, 50_000, FLAT),
    price("claude-opus-5-6", 4_000, 200, 20_000, FLAT),
    price("claude-opus-5-5", 4_000, 200, 20_000, FLAT),
    price("claude-opus-5", 5_000, 500, 25_000, FLAT),
    price("claude-opus-4-8", 5_000, 500, 25_000, FLAT),
    price("claude-opus-4-7", 5_000, 500, 25_000, FLAT),
    price("claude-opus-4-6", 5_000, 500, 25_000, FLAT),
    price("claude-opus-4-5", 5_000, 500, 25_000, FLAT),
    price("claude-opus-4-1", 15_000, 1_500, 75_000, FLAT),
    price("claude-opus-4", 15_000, 1_500, 75_000, FLAT),
    price("claude-sonnet-5-6", 2_000, 100, 10_000, FLAT),
    price("claude-sonnet-5-5", 2_000, 100, 10_000, FLAT),
    price("claude-sonnet-5", 2_000, 200, 10_000, FLAT),
    price("claude-sonnet-4-6", 3_000, 300, 15_000, FLAT),
    price("claude-sonnet-4-5", 3_000, 300, 15_000, FLAT),
    price("claude-sonnet-4", 3_000, 300, 15_000, FLAT),
    price("claude-haiku-5-5", 100, 10, 500, HAIKU_LONG),
    price("claude-haiku-4-5", 1_000, 100, 5_000, FLAT),
    // The other names of two of them.
    price("claude-opus-4-0", 15_000, 1_500, 75_000, FLAT),
    price("claude-sonnet-4-0", 3_000, 300, 15_000, FLAT),
];

static OPENAI: [Price; 29] = [
    price("gpt-6.3-astra", 8_000, 400, 40_000, OPENAI_LONG),
    price("gpt-6.2-astra", 8_000, 400, 40_000, OPENAI_LONG),
    price("gpt-6-astra", 10_000, 1_000, 50_000, OPENAI_LONG),
    price("gpt-6.2-sol", 2_000, 100, 10_000, OPENAI_LONG),
    price("gpt-6.1-sol", 2_000, 100, 10_000, OPENAI_LONG),
    price("gpt-6-sol", 2_000, 200, 10_000, OPENAI_LONG),
    price("gpt-6.1-terra", 1_000, 50, 5_000, OPENAI_LONG),
    price("gpt-6-luna", 100, 10, 500, OPENAI_LONG),
    price("gpt-5.6-sol", 5_000, 500, 30_000, OPENAI_LONG),
    price("gpt-5.6-terra", 2_000, 200, 12_000, OPENAI_LONG),
    price("gpt-5.6-luna", 200, 20, 1_200, OPENAI_LONG),
    price("gpt-5.5", 5_000, 500, 30_000, OPENAI_LONG),
    price("gpt-5.5-pro", 30_000, 30_000, 180_000, OPENAI_LONG),
    price("gpt-5.4", 2_500, 250, 15_000, OPENAI_LONG),
    price("gpt-5.4-pro", 30_000, 30_000, 180_000, OPENAI_LONG),
    price("gpt-5.4-mini", 750, 75, 4_500, FLAT),
    price("gpt-5.4-nano", 200, 20, 1_250, FLAT),
    price("gpt-5.2", 1_750, 175, 14_000, FLAT),
    price("gpt-5.2-pro", 21_000, 21_000, 168_000, FLAT),
    price("gpt-5.1", 1_250, 125, 10_000, FLAT),
    price("gpt-4.1", 2_000, 500, 8_000, FLAT),
    price("gpt-4.1-mini", 400, 100, 1_600, FLAT),
    price("gpt-4o", 2_500, 1_250, 10_000, FLAT),
    price("gpt-4o-mini", 150, 75, 600, FLAT),
    // These make pictures. What goes in is words or pictures, and the reply counts them
    // together: all of it is taken at the price of pictures, the higher one.
    price("gpt-image-2.6-sunburst", 8_000, 2_000, 30_000, FLAT),
    price("gpt-image-2.6-flare", 8_000, 2_000, 30_000, FLAT),
    price("gpt-image-2.5-sunburst", 8_000, 2_000, 30_000, FLAT),
    price("gpt-image-2.5-flare", 8_000, 2_000, 30_000, FLAT),
    price("gpt-image-2", 8_000, 2_000, 30_000, FLAT),
];

/// Who a bot's model requests go to, as far as money goes.
#[derive(Clone, Copy, Default)]
pub enum Billing {
    /// Nothing is charged per request: a plan, or a server on this Mac.
    Free,
    /// A provider with a published price list.
    Listed(&'static [Price]),
    #[default]
    Unknown,
}

impl Billing {
    /// Of the model server at `url`. Only the provider's own host has the provider's prices: a
    /// gateway in between has its own.
    pub fn of(url: &str) -> Billing {
        let Ok(uri) = url.parse::<ureq::http::Uri>() else {
            return Billing::Unknown;
        };
        let host = uri.host().unwrap_or_default().to_ascii_lowercase();
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let loopback = bare
            .parse::<std::net::IpAddr>()
            .map_or(bare == "localhost", |ip| ip.is_loopback());
        match bare {
            _ if loopback => Billing::Free,
            "api.anthropic.com" => Billing::Listed(&ANTHROPIC),
            "api.openai.com" => Billing::Listed(&OPENAI),
            _ => Billing::Unknown,
        }
    }

    /// What a request answered by `model` cost, in millionths of a dollar, rounded up; `None`
    /// when that is not known.
    pub fn cost(self, model: Option<&str>, used: Tokens) -> Option<u64> {
        let list = match self {
            Billing::Free => return model.map(|_| 0),
            Billing::Listed(list) => list,
            Billing::Unknown => return None,
        };
        let model = model?;
        let price = list.iter().find(|p| is_model(model, p.model))?;
        let cached = used.cached.min(used.input);
        let written = used.cache_write.min(used.input - cached);
        let plain = used.input - cached - written;
        let (input, output) = match used.input > price.long.over {
            true => (price.long.input, price.long.output),
            false => (10, 10),
        };
        // In hundredths of a price per billion, times tenths: writing to the cache costs a
        // quarter more than reading plain input, at both providers.
        let of = |tokens: u64, price: u64, percent: u64, tenths: u64| {
            u128::from(tokens) * u128::from(price) * u128::from(percent) * u128::from(tenths)
        };
        let sum = of(plain, price.input, 100, input)
            + of(written, price.input, 125, input)
            + of(cached, price.cached, 100, input)
            + of(used.output, price.output, 100, output);
        Some(u64::try_from(sum.div_ceil(1_000_000)).unwrap_or(u64::MAX))
    }
}

/// Whether `id` is `model`, or one dated release of it (`-20260115`, `-2026-01-15`).
fn is_model(id: &str, model: &str) -> bool {
    let Some(rest) = id.strip_prefix(model) else {
        return false;
    };
    let Some(date) = rest.strip_prefix('-') else {
        return rest.is_empty();
    };
    let digits: Vec<&str> = date.split('-').collect();
    let numeric = date.bytes().all(|b| b.is_ascii_digit() || b == b'-');
    numeric
        && match digits[..] {
            [day] => day.len() == 8,
            [y, m, d] => (y.len(), m.len(), d.len()) == (4, 2, 2),
            _ => false,
        }
}
