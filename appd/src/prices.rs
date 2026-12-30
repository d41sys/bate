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

static OPENAI: [Price; 24] = [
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

#[cfg(test)]
mod tests {
    use super::*;

    fn used(input: u64, cached: u64, cache_write: u64, output: u64) -> Tokens {
        Tokens {
            input,
            cached,
            cache_write,
            output,
        }
    }

    const CLAUDE: &str = "https://api.anthropic.com/v1";
    const GPT: &str = "https://api.openai.com/v1";

    #[test]
    fn a_request_costs_the_published_price_of_its_model_with_its_cache_counted_apart() {
        let claude = Billing::of(CLAUDE);
        // $4 and $20 a million; half the input from the cache at $0.20, a tenth written at $5.
        let cost = claude.cost(
            Some("claude-opus-5-6"),
            used(1_000_000, 500_000, 100_000, 100_000),
        );
        assert_eq!(cost, Some(1_600_000 + 100_000 + 500_000 + 2_000_000));
        let gpt = Billing::of(GPT);
        assert_eq!(
            gpt.cost(Some("gpt-6-luna"), used(200_000, 0, 0, 100_000)),
            Some(20_000 + 50_000)
        );
        // The least use of a model that costs is not free.
        assert_eq!(gpt.cost(Some("gpt-6-luna"), used(1, 0, 0, 0)), Some(1));
    }

    #[test]
    fn a_long_request_pays_the_long_price_for_all_of_it() {
        let gpt = Billing::of(GPT);
        let model = Some("gpt-6.2-sol");
        assert_eq!(gpt.cost(model, used(272_000, 0, 0, 0)), Some(544_000));
        assert_eq!(
            gpt.cost(model, used(300_000, 0, 0, 100_000)),
            Some(1_200_000 + 1_500_000)
        );
        let claude = Billing::of(CLAUDE);
        let haiku = Some("claude-haiku-5-5");
        assert_eq!(claude.cost(haiku, used(100_000, 0, 0, 0)), Some(10_000));
        assert_eq!(claude.cost(haiku, used(200_000, 0, 0, 0)), Some(100_000));
    }

    #[test]
    fn a_dated_release_has_its_models_price_and_another_model_has_none() {
        let claude = Billing::of(CLAUDE);
        let million = used(1_000_000, 0, 0, 0);
        for (id, cost) in [
            ("claude-opus-4-20250514", Some(15_000_000)),
            ("claude-sonnet-4-5-20250929", Some(3_000_000)),
            ("claude-opus-5-7", None),
            ("claude-opus-5-6-turbo", None),
            ("gpt-6-sol", None),
        ] {
            assert_eq!(claude.cost(Some(id), million), cost, "{id}");
        }
        let gpt = Billing::of(GPT);
        assert_eq!(
            gpt.cost(Some("gpt-4o-2024-08-06"), million),
            Some(2_500_000)
        );
        assert_eq!(gpt.cost(Some("gpt-5.4-ultra"), million), None);
    }

    #[test]
    fn a_plan_and_this_macs_own_server_are_free_and_any_other_server_is_not_known() {
        let million = used(1_000_000, 0, 0, 0);
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:8080/v1",
            "http://[::1]:1234/v1",
        ] {
            assert_eq!(
                Billing::of(url).cost(Some("llama"), million),
                Some(0),
                "{url}"
            );
        }
        for url in [
            "https://gateway.example/v1",
            "https://api.anthropic.com.example/v1",
            "http://192.168.1.20:11434/v1",
            "not a url",
        ] {
            let cost = Billing::of(url).cost(Some("claude-opus-5-6"), million);
            assert_eq!(cost, None, "{url}");
        }
        // Another server than the one asked answered: nobody says which model it was.
        assert_eq!(Billing::of(CLAUDE).cost(None, million), None);
        assert_eq!(Billing::Free.cost(None, million), None);
        assert_eq!(
            Billing::default().cost(Some("claude-opus-5-6"), million),
            None
        );
    }

    #[test]
    fn huge_counts_do_not_overflow() {
        let all = used(u64::MAX, 0, 0, u64::MAX);
        let cost = Billing::of(CLAUDE).cost(Some("claude-opus-4"), all);
        assert_eq!(cost, Some(u64::MAX));
    }
}
