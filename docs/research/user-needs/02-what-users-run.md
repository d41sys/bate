# What people really run on personal agents

In 114 hand-coded setups (85 OpenClaw showcase posts, 29 Reddit setups), the most common jobs are coding from chat, then a block of daily-admin jobs (reminders, family logistics, notes, email, digests, calendar, a morning brief), and people mostly reach the agent through Telegram or WhatsApp on a machine that stays on.

Written 2026-12-21 for the ranked feature specs. Terms follow [`GLOSSARY.md`](../../../GLOSSARY.md).

Labels used in every table: **DO** = what people do (their own setup posts, usage data). **SAY** = what they say they want (advice, wishes, complaints). **BET** = what vendors build.

## How this was counted

I read each source in full (or the fields named below) and coded it by hand on 2026-12-21. One setup = one person. A setup can carry many job tags, so counts add up to more than the sample.

| Sample | What it is | n | How coded | Bias to know |
|---|---|---|---|---|
| **S** | [openclaw.ai/showcase](https://openclaw.ai/showcase): 6 "Featured Builds" + 79 "More From the Community" (each links an X post). Page is undated. | 85 | One tag set per post, from the post text or the page summary. | Chosen by the vendor. Heavy on developers: 18 posts are tooling or comments with no personal job. |
| **R** | 29 first-person setups from Reddit posts and replies: [3-month Pi](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily), [replacing ChatGPT](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw), [Ways OpenClaw changed my life](https://www.reddit.com/r/openclaw/comments/1rb84h4/ways_openclaw_has_changed_my_life), [3 weeks of Claw](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up), [Hermes all day](https://www.reddit.com/r/aiagents/comments/1xxc383/what_my_hermes_assistant_actually_does_all_day/?show=all) (5 posts), plus 4 replies in [Does OpenClaw do anything](https://www.reddit.com/r/openclaw/comments/1r0wks3), 16 in [what are you using it for](https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that), 4 in [better_claw thread](https://www.reddit.com/r/better_claw/comments/1tb2wlt/what_people_are_actually_using_openclaw_for_no). | 29 | Same as S. | Posts that answer "what do you use it for" list only the best parts. Mostly OpenClaw users. |
| **A** | [awesome-openclaw-usecases](https://github.com/hesamsheikh/awesome-openclaw-usecases) README: 43 rows, 42 unique files (one row is listed twice). | 42 | One **primary job** per entry (the README description). | A curated list: "submit only use cases you worked with for at least a day". Crypto is banned. |
| **H** | Hermes Agent's [user stories page](https://hermes-agent.nousresearch.com/docs/user-stories) (read through a [copy of it](https://github.com/ksimback/hermes-ecosystem/blob/main/research/docs/user-stories.md); the live page returned only a stub). | 440 stories | Uses the page's own 15 categories. I did not recode. | Scraped by the vendor from X, Reddit, HN, Discord. Stories dated 2026-12-01 to 12-03. |
| **N** | [Ask HN: What's your current AI agentic setup?](https://news.ycombinator.com/item?id=50366117), 2026-11-04. Fetched all comments from the [Algolia API](https://hn.algolia.com/api/v1/items/50366117). Item 50377455 in the brief is one comment inside this thread (by `vekker`). | 411 top-level, 716 in all | Regex counts for names; I hand-read the top-level answers to question 5 ("broader agent platforms like OpenClaw / Hermes Agent / Grok bot / Dots / Muse?"). | Asker wanted coding setups. Readers are developers. |

Counts from H and N are not mixed into the S + R tables. They get their own rows.

## 1. Jobs by count

S + R = 114 setups. Share = count / 114. Examples link to one setup each.

| Rank | Job | S (of 85) | R (of 29) | Total | Share | Example |
|---|---|---|---|---|---|---|
| 1 | Coding, deploys, PRs from chat | 30 | 6 | 36 | 32% | [fix a Railway deploy by voice](https://x.com/georgedagg_/status/2012119327147798753); [features from a phone via Telegram](https://x.com/chrisbanes/status/2012507246874255661) |
| 2 | Reminders, to-dos, follow-ups | 9 | 9 | 18 | 16% | [Things to-do + cron reminders](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up) |
| 2 | Family and household logistics (meals, kids, spouse, birthdays) | 9 | 9 | 18 | 16% | [Sunday 9am household roundup](https://x.com/tonylongname/status/2008970037013381165); [fridge photo to meal plan to grocery list](https://www.reddit.com/r/better_claw/comments/1tb2wlt/what_people_are_actually_using_openclaw_for_no) |
| 2 | Notes, second brain, memory | 10 | 8 | 18 | 16% | [bloodwork into a Notion database](https://x.com/danpeguine/status/2013388700479058068) |
| 5 | Email: triage, summaries, drafts | 9 | 8 | 17 | 15% | [daily unread-mail summary to WhatsApp, todos created](https://x.com/DhruvalGolakiya/status/2009688047747764575) |
| 6 | Research, news and content digests | 9 | 7 | 16 | 14% | [HN links it thinks I would like](https://x.com/_KevinTang/status/2013499715892006998); [daily YouTube summaries](https://x.com/chrisrodz35/status/2013257743004545257) |
| 7 | Calendar and scheduling | 7 | 7 | 14 | 12% | [chat-based calendar for work, personal, family](https://x.com/theaaron/status/2013089675552968761) |
| 8 | Morning brief (named as such, or a daily scheduled summary of day, mail, weather) | 5 | 7 | 12 | 11% | [7:00 brief, 8:30 nudge, 9:30 mail summary](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up); [05:00 brief](https://www.reddit.com/r/aiagents/comments/1xxc383/what_my_hermes_assistant_actually_does_all_day/?show=all) |
| 9 | Errands: shopping, bookings, claims, car deals | 8 | 2 | 10 | 9% | [supermarket order with MFA read from iMessage](https://x.com/dreetje/status/2013645067441844697); [car dealer negotiation](https://x.com/astuyve/status/2013811099028557966) |
| 10 | Content and social posting | 6 | 3 | 9 | 8% | [daily cron writes posts, sends to n8n](https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that) |
| 10 | Health, fitness, habits | 4 | 5 | 9 | 8% | [Garmin sleep and exercise log](https://x.com/bangkokbuild/status/2013024865393975718) |
| 12 | Finance: spend, stocks, invoices | 2 | 5 | 7 | 6% | [daily API-spend report](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw) |
| 13 | Sales, CRM, leads | 3 | 3 | 6 | 5% | [proposals and HubSpot pushes](https://www.reddit.com/r/openclaw/comments/1rb84h4/ways_openclaw_has_changed_my_life) |
| 13 | Build a site, app or toy | 4 | 2 | 6 | 5% | [mom's dance-school site updated over WhatsApp](https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that) |
| 15 | Home automation (lights, speakers, energy) | 4 | 0 | 4 | 4% | [found HomePods, built a skill](https://x.com/localghost/status/2014763987683225685) |
| 15 | Monitoring: prices, sites, alerts | 3 | 1 | 4 | 4% | [flight prices, restaurant slots](https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that) |

Not a job: 18 of the 85 S posts are skills, plugins, hardware or praise with no personal job (for example [a $35 holo cube](https://x.com/andrewjiang/status/2013140793649734032)).

What this table says, stated carefully:

- **DO.** Coding is the largest single job, but only in S (35% of S, 21% of R). In R, the top jobs are reminders, family, notes, email, brief and calendar.
- **DO.** In S, 39 of 85 posts (46%) are coding, building or tooling only. 46 carry at least one other job.
- **DO.** Home automation and monitoring are rare here (4 of 114 each). Not found: a source where they lead. In the vendor-run [better_claw thread](https://www.reddit.com/r/better_claw/comments/1tb2wlt/what_people_are_actually_using_openclaw_for_no), the poster lists Home Assistant and a campsite sniper as single cases.
- **SAY, vendor (unverified).** A BetterClaw poster ranks first tasks: morning briefing, email triage, reminders, meeting prep, research ([post, 2026-08-24](https://www.reddit.com/r/better_claw/comments/1vx5xhl/the_10_most_common_first_tasks_people_create_on)). It claims "over 40% of active agent users run some version" of a morning briefing, with no data shown. I did not count it.

### 1b. The curated list (A), by primary job

[awesome-openclaw-usecases](https://github.com/hesamsheikh/awesome-openclaw-usecases), n = 42 unique entries.

| Primary job | Entries | Examples |
|---|---|---|
| Research, news and paper digests | 7 | [Daily Reddit Digest](https://github.com/hesamsheikh/awesome-openclaw-usecases/blob/main/usecases/daily-reddit-digest.md), arXiv Paper Reader, HF Papers |
| Content and social production | 7 | X/Twitter Automation, Podcast Pipeline, AI Video Editing |
| Build, dev-ops, project management | 7 | Autonomous Game Dev Pipeline, [Self-Healing Home Server](https://github.com/hesamsheikh/awesome-openclaw-usecases/blob/main/usecases/self-healing-home-server.md) |
| Business ops (CRM, support, meetings, team) | 5 | Personal CRM, Multi-Channel Customer Service, Meeting Notes |
| Daily admin (brief, inbox, tasks, family calendar) | 5 | [Custom Morning Brief](https://github.com/hesamsheikh/awesome-openclaw-usecases/blob/main/usecases/custom-morning-brief.md), Inbox De-clutter, Todoist, [Family Calendar](https://github.com/hesamsheikh/awesome-openclaw-usecases/blob/main/usecases/family-calendar-household-assistant.md) |
| Notes, knowledge base, memory | 3 | Second Brain, Personal Knowledge Base |
| Phone and voice | 3 | [Phone Call Notifications](https://github.com/hesamsheikh/awesome-openclaw-usecases/blob/main/usecases/phone-call-notifications.md), Phone-Based Personal Assistant |
| Health and habits | 2 | Health & Symptom Tracker, Habit Coach |
| Finance and markets | 2 | AI Earnings Tracker, Polymarket Autopilot |
| Other | 1 | OpenClaw as Desktop Cowork |

**BET/DO mix.** Only 5 of 42 entries are daily admin. The list leans toward builders and creators. Its own README names the problem: the bottleneck is "finding ways it can improve your life".

### 1c. Other lists

| Source | What it shows | Label |
|---|---|---|
| Hermes user stories (H), 440 stories | Dev Workflow 82 (18.6%), Personal Assistant 70 (15.9%), Business Ops 64 (14.5%), Integrations 37, Creative 32, Enterprise 24, Meta 23, Cost 21, Research 17, Privacy 17, Content 14, Messaging 13, Marketing 11, General 9, Trading 6. Sources: Discord 116, X 130, Reddit 85, GitHub 40, Blog 30, YouTube 19, HN 9. | DO, vendor-collected |
| [awesome-hermes-usecases](https://github.com/eggressive/awesome-hermes-usecases) | 10 categories; the first entry, Daily Briefing Bot, is called "the canonical 'hello world' of Hermes automation". I did not count entries. | BET |
| [nanobot community page](https://nanobot.wiki/community) | 12 projects: one is a [Morning briefing](https://nanobot.wiki/community) (07:40, reads two days of journal, email with a WeChat fallback); the rest are tools, UIs, hardware, a trading scan and a multi-agent system. | DO |
| [ZeroClaw guide](https://zeroclaw.net/blog/zeroclaw-use-cases), 2026-10-31 | Three example workflows: file summary, message to action table, scheduled digest. A tutorial, not usage data. | BET |
| Ask HN thread (N) | 41 of 716 comments match "OpenClaw", 57 match "Hermes", 22 match "dots", 4 match "duet" (regex; "dots" also hits the plain word). 0 match "poke", "nanobot", "zeroclaw". Coding agents dominate the thread. | DO |

HN question 5, hand-read (top-level answers; ±3 on each number because some answers are vague):

| Answer | Comments |
|---|---|
| Using at least one personal-agent platform | 26 (Hermes 14, Grok Bot 5, Dots 6, OpenClaw 3, Muse 1, Duet 1; some name several) |
| Tried one and dropped it, or found nothing to use it for | 22 |
| Not using or not interested | the rest |

Examples: "[Played with OpenClaw and Hermes in the past, cool ideas but execution fell flat. I currently use Dots and Duet for little things (mostly monitoring communications)](https://news.ycombinator.com/item?id=50367272)"; "[Tried OpenClaw earlier this year, when it was such a hype… Every update something broke… Switched to Hermes Agent running on a Mac Mini](https://news.ycombinator.com/item?id=50377455)".

### 1d. Hosted products: what their own reviewers run

| Product | Jobs the reviewer ran | Source | Label |
|---|---|---|---|
| Poke | 10:00 AI news, 11:00 market brief, Gmail alerts, in iMessage, 6–7 months | [canberk.me, 2026-09-23](https://canberk.me/blog/poke-imessage-experience) | DO |
| Claude Duet | morning brief, nudges on unanswered mail, email replies with pitches, fact sheet, freelance dashboard, travel plan, scheduled research briefs | [Lifehacker, 2026-12-16](https://lifehacker.com/tech/i-tried-claude-duet-and-its-surprisingly-useful-but-pricey); [The Verge, 2026-11-13](https://www.theverge.com/ai-artificial-intelligence/1032518/claude-duet-ai-agent-hands-on?lang=de) | DO |
| ChatGPT Dots | 17 work tasks over 3 days: morning summary, GitHub week summary, Drive search, Slack summary, calendar edits, mail send, Notion pages, a daily 08:30 scheduled summary | [EarthLink Network test, 2026-10-07 to 09](https://www.eln.ne.jp/article/chatgpt-dots-hands-on) | DO |
| Lindy | inbox triage, call recaps, invoice chasing, weekly client reports, Monday overdue-invoice sweep | [Hack'celeration, 2026-06-09](https://hackceleration.com/labs/review/lindy) | BET + reviews |

## 2. Channel used to talk to the agent

Cells count setups that name the channel. "Not stated" is the rest of the sample. A setup can name two.

| Channel | S (of 85) | R (of 29) | HN comments (N) | Files in A that mention it (of 42) |
|---|---|---|---|---|
| Telegram | 10 | 7 | 6 | 18 |
| WhatsApp | 9 | 2 | 1 | 2 |
| Discord | 3 | 5 | 0 | 13 |
| Slack | 2 | 1 | 3 | 7 |
| iMessage / SMS | 1 | 1 | 1 | 3 |
| Voice call or voice note | 3 (ring, voice deploy, voice calls) | 1 | 0 | — |
| Email to the agent | 0 | 1 | 1 (custom agent) | — |
| Not stated | 61 | 14 | — | — |

Notes:

- **DO.** Where a channel is named, Telegram leads (17 of 39 named across S and R), then WhatsApp (11), Discord (8). Only 15 of 29 R setups and 24 of 85 S setups name one.
- **SAY.** Telegram is the default because setup is easy: "[Telegram is the easiest option and the one that just works basically right out of the box](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up)" (the same author says iMessage is their main app).
- **SAY.** Complaints about each: "[Telegram sucks. Discord is the best UI for OpenClaw](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw)" (one chat per topic, but naming and sorting is manual); iMessage was a "[shitshow](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw)" that one reply-writer turned off after a month of bug testing, moving to WhatsApp on a spare eSIM.
- **BET.** The hosted products pick a channel for you: Poke is [Apple Messages, Telegram, WhatsApp, RCS](https://poke.com/docs); Claude Duet has [its own app for Mac, iPhone, Android and web](https://lifehacker.com/tech/i-tried-claude-duet-and-its-surprisingly-useful-but-pricey); ChatGPT Dots lives inside ChatGPT and can be [added to Slack](https://www.eln.ne.jp/article/chatgpt-dots-hands-on); Lindy is [Slack, iMessage/SMS, email, Gmail extension](https://hackceleration.com/labs/review/lindy). Hermes' gateway lists Telegram, Discord, Slack, WhatsApp, Signal, Matrix, Email, SMS ([README](https://github.com/eggressive/awesome-hermes-usecases)).
- **DO.** The agent also needs its own channel to other people. 6 setups give it its own number, Apple ID or mailbox ([Mac mini with its own Apple ID, Gmail and GitHub](https://x.com/localghost/status/2014568799824212004); [eSIM, WhatsApp, Twilio voice](https://www.reddit.com/r/openclaw/comments/1r0wks3)).

## 3. Where it runs

Setups that say where. Most posts do not say, so the base is small.

| Where | S | R | N (HN, any depth) | Examples |
|---|---|---|---|---|
| Mac mini | 1 | 2 | 3 | [3 weeks of Claw](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up); [Hermes on a Mac Mini](https://news.ycombinator.com/item?id=50377455); [local-first assistant, Mac Mini M4, 24/7](https://www.reddit.com/r/LocalLLaMA/comments/1s3p9n9/my_localfirst_ai_assistant_on_a_mac_mini_m4_whats) |
| VPS (Hetzner, Hostinger, Ubuntu) | 2 | 1 (moved to laptop) | 3 | [4 agents on a VPS via Telegram](https://x.com/iamtrebuh/status/2011260468975771862); 4 more Reddit replies name a VPS without jobs |
| Raspberry Pi | 1 | 1 | 1 | [3 months on a Pi, Telegram](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily) |
| Home server, NAS, NUC, DGX Spark, homelab | 2 | 2 | 3 | [OpenClaw on NAS, PC, Mac Studio](https://x.com/andytorres_a/status/2012265108697923809) |
| Laptop or desktop Mac | 0 | 1 (same person as the VPS row) | 1 | [moved from a VPS to a personal Mac laptop](https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that) |
| Several machines | 1 | 1 | 1 | [one always-on host plus a Mac, sharing an Obsidian vault](https://www.reddit.com/r/aiagents/comments/1xxc383/what_my_hermes_assistant_actually_does_all_day/?show=all); [3 Hermes instances: laptop, home server, VPS](https://news.ycombinator.com/item?id=50373357) |
| Vendor cloud (by design) | — | — | — | Duet "[works on its own computer in the cloud, so it keeps going after you close the app](https://botgrades.com/claude-duet-review/)"; Dots has a cloud computer, and a Mac connection for local files ([EarthLink test](https://www.eln.ne.jp/article/chatgpt-dots-hands-on)) |
| Not stated | 78 | 22 | — | |

Notes:

- **SAY.** Advice is to use an always-on box: "[Run it on a dedicated always-on machine. A Mac Mini running 24/7… is the setup most power users land on](https://www.reddit.com/r/openclawsetup/comments/1ratn8g)"; "[I find at least one 24/7 machine with agent running, that you can reach from anywhere to be worth it](https://news.ycombinator.com/item?id=50378479)".
- **DO.** Cheap boxes appear: Pi, NAS, a $600 Mac mini ([source](https://www.reddit.com/r/LocalLLaMA/comments/1s3p9n9/my_localfirst_ai_assistant_on_a_mac_mini_m4_whats)). Not found: any count of how many people run it on the same laptop they work on and sleep it.
- **DO, pain.** Self-hosting costs time. "[Updates were mixed… config drift… spent hours debugging, fixing or rolling back](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily)" (13 weeks on a Pi); one full rebuild and two restores from backup in six weeks ([reply, Hostinger VPS](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw)).
- **BET.** Dots, Duet and Grok Bot run in the vendor cloud (Muse not checked). [How-To Geek (2026-12-20)](https://www.howtogeek.com/ive-tried-chatgpt-dots-claude-duet-and-grok-bot-but-hermes-a-free-open-source-agent-is-what-i-actually-use-daily/) says the reason he went back to Hermes on his own box: "[You're at the mercy of each bot's maker in what they allow them to do](https://www.howtogeek.com/ive-tried-chatgpt-dots-claude-duet-and-grok-bot-but-hermes-a-free-open-source-agent-is-what-i-actually-use-daily/)".

## 4. First job set up

Counted only where the person (or a guide) says what came first. n is small; no rate can be given.

| Source | First job | Label |
|---|---|---|
| [r/openclawsetup, 2026-02-21](https://www.reddit.com/r/openclawsetup/comments/1ratn8g) | "Morning briefing: the most popular 'first real use case'". Advice: day 5–6, one workflow (briefing, email drafts or calendar). | SAY |
| [marcos_pereira reply, 2026-04-13](https://www.reddit.com/r/openclaw/comments/1rj00va/my_openclaw_agent_calls_me_every_morning_now_and) | "my first use case was… send me the weather report every morning at 8 AM". It failed ("no way to do this"). | DO |
| [nanobot field report, 2026-08-07](https://pickmcp.com/blog/guides/nanobot-self-hosted-agent) | "The first task was… a scheduled digest": episode summaries, twice a day. The scrape step kept failing. | DO |
| [Hermes Daily Briefing Bot](https://github.com/eggressive/awesome-hermes-usecases) | "The canonical 'hello world' of Hermes automation". | BET |
| [Hermes guide, Ofer Langer](https://oferlanger.com/guides/hermes-agent-setup) | The setup guide's title is "Set up Hermes Agent for a morning briefing": connect Gmail, give it a first standing task. | BET |
| [BetterClaw post, 2026-08-24](https://www.reddit.com/r/better_claw/comments/1vx5xhl/the_10_most_common_first_tasks_people_create_on) | #1 morning briefing, #2 email triage ("usually within a day"), #3 reminders. Ranking with no data. | SAY, vendor |
| [r/openclaw reply, 2026-05](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily) | "Best starter workflow is boring on purpose: pick one narrow inbox/calendar trigger and make the agent do one safe thing. Broad daily sweeps are where these setups get weird fast." | SAY |
| [3-month Pi post, 2026-05-11](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily) | "Start with one messaging channel, one reliable model, one memory habit, one cron and one real workflow." | SAY |
| [Claude Duet, Lifehacker](https://lifehacker.com/tech/i-tried-claude-duet-and-its-surprisingly-useful-but-pricey) | "Connect the services you use every day, like Gmail, Google Calendar, and Todoist… ask Claude Duet to suggest things it can do for you." Morning brief is one of its default features. | BET |
| [Hermes, How-To Geek](https://www.howtogeek.com/ive-tried-chatgpt-dots-claude-duet-and-grok-bot-but-hermes-a-free-open-source-agent-is-what-i-actually-use-daily/) | After earlier failures: "asked it to interview me, and started there". | DO |
| [Dots test](https://www.eln.ne.jp/article/chatgpt-dots-hands-on) | First task in the table: "today and tomorrow's events and mail that needs a reply, in 5 lines". | DO |
| [OpenClawUseCases beginner post](https://www.reddit.com/r/OpenClawUseCases/comments/1s4rdvc/openclaw_for_complete_beginners_the_first_3/ocyddvg?sort=new) | Web search, skill finder, safety scan; "don't give full access to email/calendar on day 1". | SAY |

What this says:

- **DO + SAY.** Where a first job is named, it is a scheduled summary (brief or digest) in 6 of 12 rows, plus one one-off summary (Dots). The others are an inbox or calendar trigger, or no job. It is read-only and ends in a message.
- **SAY.** People advise starting narrow, read-only, one channel. The gate for write access is time: one reply says "[took me like 3 weeks before i trusted mine to send anything without me looking at it first](https://www.reddit.com/r/better_claw/comments/1vx5xhl/the_10_most_common_first_tasks_people_create_on)".
- Not found: a survey that asks "what did you set up first" with a sample size.

## 5. Praise and complaint themes

Reviews, app-store ratings and hands-on write-ups of the hosted products. I list what the reviewer says, with the source.

### 5a. Claude Duet (iPhone app, Mac, Android, web)

| Praise | Complaint |
|---|---|
| Proactive morning brief and follow-ups: "It also nudged me to follow up on a couple of unanswered emails, and wrote the drafts for me" ([Lifehacker](https://lifehacker.com/tech/i-tried-claude-duet-and-its-surprisingly-useful-but-pricey)). | Burns usage fast: "all that automation consumed a whopping $97.20 in usage credits" in about two days (Lifehacker); "how fast it uses up Claude usage limits" is the most common one-star theme ([Bot Grades](https://botgrades.com/claude-duet-review/)). |
| Connects sources: "it was able to connect the dots between something said in a meeting and a direct message in Slack" ([The Verge](https://www.theverge.com/ai-artificial-intelligence/1032518/claude-duet-ai-agent-hands-on?lang=de)). | Nags: "a slightly neurotic personal assistant", misjudged urgency and a 7 AM time zone (Verge). |
| Approve before anything is sent: "I especially appreciate being able to review work and approve actions before anything gets sent" ([App Store review, 2026-11-25](https://apps.apple.com/us/app/claude-duet-by-anthropic/id6803276000?platform=iphone&see-all=reviews)). | Morning brief did not fire for the Lifehacker reviewer; weaker tool use than the main Claude app; one account per service (Bot Grades summary of the newest 100 reviews). |
| Check-ins by text or voice "while I'm walking my dog or driving" (App Store review, 2026-11-10). | A separate app: "some users aren't happy it comes as a separate app" ([TechRadar headline](https://www.techradar.com/ai-platforms-assistants/anthropic-finally-ends-the-wait-list-for-its-proactive-claude-duet-ai-agent-but-some-users-arent-happy-it-comes-as-a-separate-app); headline only). |
| Fixed "3 of my current tasks that I had completely forgotten about" (App Store review, 2026-10-30). | "It is hard to see the past conversation" ([App Store review, Scsp16](https://apps.apple.com/us/app/claude-duet-by-anthropic/id6803276000?platform=iphone&see-all=reviews)); no live view or takeover of its browser ([Bot Grades](https://botgrades.com/claude-duet-review/)). |

Ratings, because they moved: the App Store page I fetched on 2026-12-21 shows **4.9 from 838 ratings**. [Bot Grades](https://botgrades.com/claude-duet-review/) recorded **4.2 from 339 ratings on 2026-12-03**, "down from 4.4 on 187 ratings two weeks earlier", and the 100 newest reviews (2026-11-02 to 12-01) average **3.4**, "about half are five stars… about three in ten are one star". An App Store page in another locale says the app's overall rating was recently reset, so the two numbers are not comparable.

### 5b. Poke (no app; iMessage, SMS, WhatsApp, Telegram)

| Praise | Complaint |
|---|---|
| "No app to download", "setup takes under two minutes", recipes, proactive nudges, voice memos ([Unite.AI, 2026-09-09](https://www.unite.ai/poke-review)). | "Email triage isn't very sharp yet, so it can bury something urgent while forwarding something trivial" (Unite.AI). |
| Daily routine kept for 6–7 months: AI news 10:00, market brief 11:00, Gmail alerts ([canberk.me](https://canberk.me/blog/poke-imessage-experience)). | Only Gmail and Outlook; no iCloud or Yahoo; Ultra tier $199 "steep for a product that's still occasionally unreliable" (Unite.AI). |
| | News summary had no source links; a market brief opened by saying its automation had fetched "100 TRY" for BIST 100 and re-fetched (canberk.me). |

### 5c. ChatGPT Dots (inside ChatGPT; no standalone app to rate)

One long hands-on, 2026-10-07 to 09, Pro plan, real accounts ([EarthLink Network](https://www.eln.ne.jp/article/chatgpt-dots-hands-on)):

| Praise | Complaint |
|---|---|
| Read and summarise jobs "almost all worked"; GitHub commit count matched the local count (32). | "Delete" and "send" run with no confirmation screen, even with calendar set to "confirm before changes" (1 trial). |
| Slack DM answered in 81 seconds. | Permission prompts appear only in a child conversation. One stalled ~21 minutes ("aborted by user after 1254.0s"). No notification outside the sidebar mark. |
| Asked for a draft, it drafts and stops; told to "send", it sends. | Scheduled 08:30 brief arrived at 08:44. Cost shows only as a weekly limit shared with Codex; Dots usage cannot be split out. |

Developers on HN: "[Dots is much better than Duet today](https://news.ycombinator.com/item?id=50367272)"; "[dot works even when you are out of token limit](https://news.ycombinator.com/item?id=50398817)" (reply, after Grok Bot's limit); "[Dots and Pickle to call while driving](https://news.ycombinator.com/item?id=50379119)". The Verge's hands-on ("OpenAI's Dot agent can help you work and order dinner", [link](http://www.theverge.com/ai-artificial-intelligence/1004096/openai-chatgpt-dots-hands-on-agent)): found a $100 promo in the mail while scheduling an install; "almost got there". I read the search snippet only.

### 5d. Lindy

| Praise | Complaint |
|---|---|
| Google Workspace integration, easy routines, voice tasks after meetings, weekly releases ([Hack'celeration](https://hackceleration.com/labs/review/lindy), 15 Trustpilot reviews from 2026, avg 3.3/5). | "It auto-moved all email invitations and meeting discussions to a hidden folder, and then didn't… tell me about it. I missed a few important meetings" (Trustpilot, 2026-05-25). |
| Whole Trustpilot page: 3.6/5 on 67 reviews; 36% five-star, 45% one-star (same source). | Credits "burn… for errors"; one reviewer lists 14 faults: triage not firing, SMS dead, wrong-recipient replies three times, burned "thousands of credits in failed loops". Charges after cancelling. |
| | The 2026 relaunch is a Slack-first team product at $29.99 per user per month. The earlier personal-assistant version's reviews are the harsh ones. |
| App Store listing: 11 ratings, 7 reviews ([appshunter](https://appshunter.io/ios/app/lindy/id6463051845)). One secondary report says the mobile app was pulled ([AppDuo](https://app-duo.com/en/apps/lindy), "No mobile app anymore… pulled from the app stores over bugs and low usage"; secondary). | |

### 5e. Self-hosted: what OpenClaw and Hermes users praise and complain about

| Praise | Complaint |
|---|---|
| Continuity and memory: "I can come back days later and ask 'what did we decide?'" ([3-month Pi](https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily)). | Fragile: updates break things (3-month Pi; [HN](https://news.ycombinator.com/item?id=50377455): "Every update something broke, and I spent more time fixing things than I got value out of it"). |
| Boring scheduled work "became boring in the good sense" (same post). | Cost surprise: "$60–$70 in API fees in the first few days", later ~$0.60/day for crons plus $1–2/day chatting ([3 weeks of Claw](https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up)); a cron firing every 15 minutes with LLM calls instead of scripts. |
| Personalisation: a journals-built personal profile made it feel "more personalized to me than I think ChatGPT ever was" ([replacing ChatGPT](https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw)). | "Not a polished consumer assistant… if you expect 'install it and it just runs my life', you will be disappointed." |
| Read-only first, drafts not sends: [the draft module "has no ability to send at all"](https://www.reddit.com/r/aiagents/comments/1xxc383/what_my_hermes_assistant_actually_does_all_day/?show=all). | Lost value: "[the only things that work are 'basically tasks that could be cron jobs'](https://www.reddit.com/r/better_claw/comments/1tb2wlt/what_people_are_actually_using_openclaw_for_no)". |
| A no-op gate before the model call: a script checks for new mail, no model call if nothing, so a 5-minute poll costs nothing (same Hermes post). | Chat apps: no conversation history, naming, or play-back audio compared with ChatGPT (replacing-ChatGPT post). |

## What this says people need first

Eight needs, in the users' words, with the rows they rest on. "T1" to "T5" are the numbered sections above.

- **"A message waiting for me in the morning with my day in it."** Brief + calendar + mail summary in one scheduled push. Rows: T1 rank 8 (12 of 114 setups) with calendar 14 and email 17 feeding it; T4 (first job in 7 of 10 rows); T1c (Hermes "hello world", nanobot community); T1d (Poke, Duet, Dots reviewers all ran one); T5a (Duet praise, Duet brief failure as a complaint). **Strong.**
- **"Sort my inbox, but let me press send."** Triage and drafts that stop before sending. Rows: T1 rank 5 (17 of 114); T4 ("show before sending" line is why it lasts; read-only for weeks); T5a (approve-before-send praised); T5d (inbox mistakes drive one-star reviews); T5e (draft module cannot send). **Strong.**
- **"Remember this for me, with the context."** Reminders, follow-ups, family and household logistics, calendar. Rows: T1 ranks 2, 2 and 7 (18, 18 and 14 of 114); T1d (Poke "reminders", Duet "follow up on quiet threads"); T4 (BetterClaw ranks #3, vendor). **Medium** (counts are solid; only one source ranks it as a first job, and that source is a vendor).
- **"Reach it from my phone, in the chat app I already use."** One thread, mobile first, voice notes. Rows: T2 (Telegram 17, WhatsApp 11, Discord 8 named; no channel named for 75 of 114); T1 rank 1 (coding "from my phone" in several S posts); T5a (voice check-ins while walking or driving); T5e (Telegram/Discord/iMessage friction complaints). **Strong.**
- **"It has to keep working when my laptop is closed."** An always-on place to run. Rows: T3 (SAY: always-on box is "the setup most power users land on"; 22 of 29 R and 78 of 85 S do not say, so DO evidence is thin); T3 BET (Dots, Duet and Grok Bot run in the vendor cloud); T5e (self-hosting costs hours per update). **Medium** (strong on what people say, thin on what they run).
- **"Ask me before it does anything I can't undo."** Approvals that reach me where I am. Rows: T5c (delete and send with no confirmation; prompt hidden in a child conversation stalled 21 minutes); T5a (approval praised); T5d (wrong-recipient sends); T4 (vendor post: people who give send permission on day two tend to revoke it by day five); T5e (read-only gate). **Strong.**
- **"Tell me what it costs before it burns my limit."** Visible spend per bot and per routine, and cheap routines (scripts before the model). Rows: T5a ($97.20 in two days; top one-star theme); T5d (credits vanish, charges after cancel); T5c (cost cannot be split out); T5e ($60–$70 in the first days; the no-op gate). **Strong.**
- **"Watch something and say nothing unless it changed."** Quiet monitors for prices, sites, mail from one sender. Rows: T1 rank 15 (4 of 114 DO); T1b (earnings tracker, 2 finance entries); T4 (competitor monitoring "if nothing changed, say nothing", vendor); T5e (Hermes no-op gate); T1d (Poke Gmail alerts, 6–7 months). **Weak** (people say they want it; few run it).

## Sources

1. OpenClaw showcase: <https://openclaw.ai/showcase> (read as <https://openclaw.ai/showcase.md>, 2026-12-21).
2. awesome-openclaw-usecases README and 42 use-case files: <https://github.com/hesamsheikh/awesome-openclaw-usecases>.
3. Hermes Agent user stories: <https://hermes-agent.nousresearch.com/docs/user-stories>; read through a copy: <https://github.com/ksimback/hermes-ecosystem/blob/main/research/docs/user-stories.md>.
4. awesome-hermes-usecases: <https://github.com/eggressive/awesome-hermes-usecases>.
5. nanobot community: <https://nanobot.wiki/community>; field report: <https://pickmcp.com/blog/guides/nanobot-self-hosted-agent>.
6. ZeroClaw use-case guide: <https://zeroclaw.net/blog/zeroclaw-use-cases>.
7. Ask HN, 2026-11-04: <https://news.ycombinator.com/item?id=50366117>; data: <https://hn.algolia.com/api/v1/items/50366117>.
8. Reddit, r/openclaw: <https://www.reddit.com/r/openclaw/comments/1ta6cca/roughly_3_month_running_openclaw_as_my_daily>; <https://www.reddit.com/r/openclaw/comments/1sd3298/one_month_replacing_chatgpt_with_openclaw>; <https://www.reddit.com/r/openclaw/comments/1rb84h4/ways_openclaw_has_changed_my_life>; <https://www.reddit.com/r/openclaw/comments/1r0wks3>; <https://www.reddit.com/r/openclaw/comments/1ta7294/what_are_you_actually_using_openclaw_for_that>; <https://www.reddit.com/r/openclaw/comments/1rx31x2/3_weeks_of_claw_my_basic_assistant_set_up>; <https://www.reddit.com/r/openclaw/comments/1rj00va/my_openclaw_agent_calls_me_every_morning_now_and>.
9. Reddit, other: <https://www.reddit.com/r/better_claw/comments/1tb2wlt/what_people_are_actually_using_openclaw_for_no> (vendor subreddit); <https://www.reddit.com/r/better_claw/comments/1vx5xhl/the_10_most_common_first_tasks_people_create_on> (vendor subreddit); <https://www.reddit.com/r/openclawsetup/comments/1ratn8g>; <https://www.reddit.com/r/OpenClawUseCases/comments/1s4rdvc/openclaw_for_complete_beginners_the_first_3/ocyddvg?sort=new>; <https://www.reddit.com/r/aiagents/comments/1xxc383/what_my_hermes_assistant_actually_does_all_day/?show=all>; <https://www.reddit.com/r/LocalLLaMA/comments/1s3p9n9/my_localfirst_ai_assistant_on_a_mac_mini_m4_whats>. Several were read through Redlib or Arctic Shift mirrors because Reddit blocked direct reads; scores and the newest comments may lag.
10. Claude Duet: <https://lifehacker.com/tech/i-tried-claude-duet-and-its-surprisingly-useful-but-pricey>; <https://www.theverge.com/ai-artificial-intelligence/1032518/claude-duet-ai-agent-hands-on?lang=de>; App Store reviews <https://apps.apple.com/us/app/claude-duet-by-anthropic/id6803276000?platform=iphone&see-all=reviews>; <https://botgrades.com/claude-duet-review/> (secondary; used for the 2026-12-03 rating snapshot and review summary).
11. Poke: <https://canberk.me/blog/poke-imessage-experience>; <https://www.unite.ai/poke-review>; <https://poke.com/docs>.
12. ChatGPT Dots: <https://www.eln.ne.jp/article/chatgpt-dots-hands-on>; <http://www.theverge.com/ai-artificial-intelligence/1004096/openai-chatgpt-dots-hands-on-agent> (snippet only).
13. Lindy: <https://hackceleration.com/labs/review/lindy>; <https://appshunter.io/ios/app/lindy/id6463051845>; <https://app-duo.com/en/apps/lindy> (secondary).
14. How-To Geek, 2026-12-20: <https://www.howtogeek.com/ive-tried-chatgpt-dots-claude-duet-and-grok-bot-but-hermes-a-free-open-source-agent-is-what-i-actually-use-daily/>.
15. Hermes setup guide: <https://oferlanger.com/guides/hermes-agent-setup> (title only).
16. TechRadar headline on Duet: <https://www.techradar.com/ai-platforms-assistants/anthropic-finally-ends-the-wait-list-for-its-proactive-claude-duet-ai-agent-but-some-users-arent-happy-it-comes-as-a-separate-app> (headline only, seen in the Bot Grades page).

## Not checked

- **Google Play reviews.** Not read for any product. Duet has an Android build (package `com.anthropic.aibo`, per a listing site), but I opened no Play page. ChatGPT Dots has no standalone app to review. Poke has no app.
- **Lindy App Store review text.** Only the rating counts (11 ratings, 7 reviews) from a listing site. Lindy review text is from Trustpilot via Hack'celeration's copy of 15 reviews, not the Trustpilot page.
- **Show HN personal-assistant threads.** Searched for the Ask HN thread only. No Show HN thread was read or counted.
- **r/LocalLLaMA, r/ClaudeAI, r/ChatGPT.** Read one r/LocalLLaMA post. Found, not read: several r/ClaudeAI "Claude Code + Telegram" posts (for example <https://www.reddit.com/r/ClaudeAI/comments/1sfi6i8/mac_mini_m4_24gb_wasnt_powerful_enough_for_local>). r/ChatGPT not searched. The R sample is OpenClaw-heavy for that reason.
- **Reddit's top-level counts.** I did not count posts by flair or by upvotes; the sample is posts that answer "what do you use it for", picked from search results, not random.
- **The NYT piece "4 Killer Tasks" for Dots and Muse** (2026-10-25): blocked by bot protection (HTTP 403). Not read. A Japanese compile of "411 Dots use cases from X" ([ai-kidou.jp](https://ai-kidou.jp/bm-dots-20261017), secondary) was seen as a search result and not read.
- **Meta Muse, Grok Bot, Instinct, Hark, Manus Cue.** Named in HN and reviews. Not studied.
- **Usage telemetry.** No vendor published job-level usage data that I could find (searched OpenClaw, Hermes, Poke, Duet, Lindy for "most common", "usage report", "top use cases"). The only "% of users" claim is the BetterClaw one, unsupported.
- **The 17 Dots tasks and Duet experiments** are one reviewer each. They show behavior, not frequency.
- **Retention.** No source shows which jobs are still running at day 30. One commenter asks for exactly that ([reply](https://www.reddit.com/r/better_claw/comments/1vx5xhl/the_10_most_common_first_tasks_people_create_on)).
- **HN tallies** are hand-read and may be off by three either way. Regex counts (41 OpenClaw, 57 Hermes) include replies and negative mentions.
