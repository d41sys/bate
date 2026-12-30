# User needs 04: first run and habit

How eleven personal-agent products get a new user to a first result and then to a daily habit, from their own docs and launch posts, plus every retention number found; the short answer is "connect mail and calendar, send a brief every morning, reach the user on the phone", and no source proves which of these keeps people.

Part of the user-needs research (ranked feature specs). Today is 2026-12-21. Terms follow [`GLOSSARY.md`](../../../GLOSSARY.md). Nothing was run; every product was read from its public pages.

## How to read this file

Each claim is tagged by what kind of evidence it is.

| Tag | Meaning |
|---|---|
| **DO** | Usage data: what people did (analytics, panels, counts). |
| **SAY** | What people say they want or do (surveys, interviews, founder quotes about users). |
| **BET** | What a vendor built or promises (docs, launch posts). A bet is not proof that it works. |

Products read: Claude Duet, ChatGPT dots (and Pulse, scheduled tasks), Gemini agent (and daily brief, scheduled actions), Poke, Lindy, Manus, OpenClaw, Hermes Agent, MausBot (OpenMausBot), OpenBot, Raycast AI automations. Numbers in `[n]` point to "Sources" at the bottom. "(secondary)" marks a write-up used because the primary could not be read.

Product codes used in the tables and in the last section: **D** Duet, **C** dots, **G** Gemini, **K** Poke, **L** Lindy, **M** Manus, **O** OpenClaw, **H** Hermes, **B** MausBot, **N** OpenBot, **R** Raycast.

Two products are called OpenBot. `open.bot` is by CopilotKit [43]. `openbot.run` is a different app with a different author [44][45]. Both are covered under **N**.

## Table 1: first-run steps per product (BET)

"Time to first value" is only filled when the vendor states one.

| Code | First screen asks | Connected first | Next steps before first result | Time to first value (stated) |
|---|---|---|---|---|
| D | Sign in with the Claude account (Mac: Google, email with a six-digit code, or SSO) [1][2]. | Email and calendar. "Start with your email and calendar." Apps already connected in Claude carry over [3]. | Turn on notifications; ask "What do you know about me and my work?" and correct it; then give one small task [3]. | Not found. Vendor says memory, skills and connectors are "there from your first message" [1]. |
| C | Name the dot; pick a character or pet. Set up in a desktop browser or the app's Dot tab; not on mobile web [6]. | Memory from ChatGPT; apps under Customize > Plugins; Slack; the dot's own email address works without Gmail [6]. | Give it a goal. Suggested prompts include "Every weekday morning, check my calendar and recent messages…Show me today's brief now" [7]. | Not found. |
| G | Open the Agent tab in the Gemini app (US, Canada, Australia, South Korea, free) [13][15]. | Gmail and Calendar. The older daily brief needs: 18+, US, personal Google account, Workspace connected, Memory on [14]. | Talk or type; hand off tasks [12]. | Not found. |
| K | "What's your name?" with a "Set up later" link; then a phone number. No app to install [17][21]. | Gmail or Outlook, then other apps through "recipes" (templates) (secondary) [22]. | Text it. Docs suggest one or two integrations first [22]. | Not found. Founder says people "discover dozens of uses without ever being taught" (secondary) [24]. |
| L | Sign up; add a phone number and verify with a code [28]. | Email, calendar, phone; Slack for teams [26]. Quickstart: "Connect the tools for your first job" [27]. | Pick one job you already do; review the draft; then ask for a routine [27]. | "Two minutes" for the team quickstart (search excerpt; the page version read differs) [27]. |
| M | Sign in; choose a mode (2.0 Max, 2.0, Lite, Flex) [31]. | Nothing required. | Describe a goal; Manus works in its cloud sandbox; refine [31]. | Not found. |
| O | `npx openclaw@latest`, then "Quick start". It reuses a Claude Code or Codex login or an API key, verifies it "with a real completion", asks "Keep OpenClaw running in the background?", opens the dashboard [33]. | A model; chat apps later (Telegram is "the fastest channel to set up", a bot token) [33]. | First chat is a "birth sequence": the agent asks what to call it and its vibe, offers avatars, then the user's app recommendations [35]. | Not found. |
| H | `hermes setup` asks one question: "How do you want to power Hermes?" (a free option needs no account or key) [37]. | A model; then `hermes gateway setup` for Telegram, Discord and others [37][38]. | Docs rule: "if Hermes cannot complete a normal chat, do not add more features yet" [37]. | Not found. |
| B | With a working AI: no welcome screen; the chat opens with MausBot as "Chief of Staff" and chips for what is still missing. Without one: "Welcome", sign-ins for Claude, ChatGPT, OpenCode, and "Set up later" [41][40]. | A model. | First message "lists what is left to set up" [40]. | Not found. |
| N | `open.bot`: Welcome, name, choose AI, Apps (up to ten on Cloud), Preferences ("Ask before: Every change"; notifications), then "Your first task" with suggestions [43]. `openbot.run`: install, connect a provider [44]. | A model, then apps. | Pick a suggested task and press "Start task" [43]. | Not found. |
| R | No first-run flow for automations. Settings > AI > Automations > Create; "Browse Examples" gives starting points [46]. | Whatever AI Extensions and MCP servers are installed. | Write the prompt once, choose Once, Hourly or Daily [46]. | Not found. |

What most share: the first screen asks for as little as possible (a name, a sign-in, one question), and connection of mail and calendar comes second (D, G, K, L). Hermes, OpenClaw, MausBot and OpenBot let the user skip or defer setup.

## Table 2: first proactive behavior and channel (BET unless marked)

| Code | First proactive thing | On by default? | Channel it arrives on |
|---|---|---|---|
| D | Morning brief across email and calendar, can start first steps such as draft replies; check of connected apps "every few hours"; follow-ups on quiet threads [1][3]. | Yes: "Each morning, it sends you a short brief" [1]. Can be paused or turned off [1]. | Main thread in the app; push notification if on [3]. Vendor says email and other messaging platforms are being added [4]. |
| C | No default brief found. "Your dot can research in the background and suggest ways to help"; reminders and recurring checks are asked for [6]. | Background research is on; scheduled tasks are user-made [6]. | ChatGPT, Slack, Apple Watch, in-app calls; texting (iMessage or RCS) in beta for some Pro users in the US, Canada, Mexico [6]. The dot cannot call the user at launch [6]. |
| C (Pulse) | A nightly-built morning digest of cards, Pro users on mobile, from Sep 25, 2025 [8]. | Opt-in preview [8]. | ChatGPT mobile app. Retired June 2026; OpenAI points to scheduled tasks for "a daily briefing" [9][10]. |
| G | "A tailored morning brief" from Gmail and Calendar, then quiet "unless something matters" (conflict, unpaid bill, urgent email) [12]. | Described as part of the agent [12]. | Gemini app on phone, web, desktop; the brief can also be spoken in Live ("Brief me") [14]. |
| K | Not found as a fixed brief. Homepage: it "automatically uses your integrated services and its memory to help out right on time" [20]. Typical asks: alert on emails, morning umbrella reminder [21]. | Background automations need Poke Pro [19]. | Apple Messages, Telegram, WhatsApp, RCS [18]. |
| L | Built-in routines you toggle per account: Daily briefs, urgent email alerting, follow-up bumps, meeting prep [29]. First message after phone verify is "already personalized with context from your email and calendar" [28]. | Toggles; default state not stated. | iMessage, SMS, voice notes; it can call the user [26][28]. |
| M | None by default. User creates Schedule, Triggered task or Advanced automation; "Daily briefs" is a listed example [32]. | No. | Web, desktop (Studio), mobile app, email [31]. Notification detail: not found. |
| O | An automation job replaced the old "heartbeat"; Doctor converts old monitors; a default monitor is provisioned [36]. Its content: not found. | Not verified. | Chat channels the user paired (Telegram etc.) [33][36]. |
| H | None by default. User says "Every morning at 9am, check Hacker News…send me a summary on Telegram"; results go to origin chat or another platform [39]. | No. | Telegram, Discord, Slack, WhatsApp, Signal, SMS, email and more [38]. |
| B | Chief-of-Staff bot's first message lists missing setup [40]. Automations are user-made (scheduled or webhook) [40]. | Setup list only. | Desktop; phone app is a remote [42]. |
| N | None by default. Routines, check-ins; docs advise making "nothing to report" an acceptable result [44]. | No. | App, mobile app; Slack or Teams for runs started there [43]. |
| R | None by default; examples such as a weekly plan or an evening unread summary [46]. | No. | A chat in the Raycast app; system notification if "Background Notifications" is on [46]. |

## Table 3: when the user is away from the computer (BET)

| Code | Where it runs | What happens when the user is away | Limits stated |
|---|---|---|---|
| D | Its own cloud computer and browser [1][4]. | Keeps working after the app closes; notification when ready or needing review; if the user cannot approve, it "finishes other parts of the task and brings the approval back to you later" [1][3]. | Checks accounts at set intervals, so urgent mail can arrive between checks [3]. Brief and check-ins pause when the plan limit is reached [1]. Using the Mac from the phone needs the Mac awake, Duet open, unlocked, and the user re-confirmed every 18 hours [2]. |
| C | Its own cloud computer; local computer only if the desktop app is open and online [6]. | Runs reminders, recurring tasks and background research; pause from the profile [6]. | Daily work limit "temporarily raised"; at the limit it can chat but "can't start new tasks in other threads" [6]. |
| G | Cloud ("hang up while Gemini finishes the job") [12]. | Background tasks finish; proactive nudges [12]. | Not found. |
| K | Cloud; messages go to the phone [18]. | Texts the user; background automations only on Pro [19]. | Heavy automations can hit the usage limit [19]. |
| L | Cloud [26]. | Routines run; user texts or voice-notes from the phone [28]. | Not found. |
| M | Manus Cloud sandbox; Studio can also use the user's computer [31]. | Runs schedules and triggers [32]. | Credits per task [31]. |
| O | The user's machine: a background service (LaunchAgent on macOS) [33]. | Works only while that machine is on and online. | Same. |
| H | The user's machine: one gateway process that "runs cron jobs" and delivers to chat apps [38]. | Same. Runs unfinished at restart are reconciled on the next tick [39]. | Same. |
| B | The user's computer. Phone apps "connect to your running computer or server"; "the computer awake and online" [42]. | Phone is "a remote for those bots" [42]. | Same. |
| N | The user's computer or a server [44]. | Routines, tasks and check-ins run "with nobody watching"; a run that needs an answer "waits" until the user answers [43]. | Routine needs the computer or server available [44]. A spending-limit card shows in OpenBot Mobile, but "answer it in OpenBot on your computer, or in Slack or Teams" [43]. |
| R | The user's Mac or PC with Raycast open [46]. | Missed runs fold into one run at next launch; a run needing approval "pauses and waits for you"; notification if enabled [46]. | Mac or PC "needs to be awake with Raycast open"; device-local; up to 20 per device [46]. |

## Table 4: retention and engagement numbers

Every number found, with the source and date. No source gives retention for a single feature (brief, reminder, memory); see the next section.

| Row | Tag | Number (quoted) | Population, date | Source |
|---|---|---|---|---|
| R1 | SAY | "Daily usage jumped from 19% to 25% in 2026"; 41% of AI users have tried an agent, 24% use one regularly, 32% let AI act without final approval; "Among agent users, 92% pay for AI, and 63% use it daily." | 5,067 US adults, survey fielded July 2026 (Morning Consult); report Sep 16, 2026 | Menlo Ventures [47] |
| R2 | SAY | Payers use AI daily at 50% vs 26% for non-payers; payers use agents at 65% vs 13%. | Same | Menlo [47] |
| R3 | DO | "Only 25% are engaged with it daily"; "just 4.5% of U.S. consumers had an active paid personal subscription to ChatGPT, Gemini, or Claude" as of August. | US consumers; a16z 7th edition, Oct 5, 2026 | a16z [48] |
| R4 | SAY | Most discussed task for agents in seven early-user group chats was coding and technical automation (n = 1,502). | AssistantBenchmark, as cited by a16z, Oct 2026 | a16z [48] |
| R5 | SAY (vendor claim) | Instinct: "40% of users connect a personal credit card within three weeks"; average $1,300 a month once they buy. | Founder report, as cited by a16z, Oct 2026 | a16z [48] |
| R6 | DO | ChatGPT US app stickiness (share of monthly users on a given day) averaged 40% over the year; Claude 21%; Gemini 20%. | Similarweb, 2026 (page dated about three months before Dec 2026; exact date not shown) | Similarweb [49] |
| R7 | DO | "45% of users who joined in February 2026 were still active six months later, up from 25.8% for the January 2025 cohort." | Claude app and web, Similarweb, Sep 24, 2026 | Similarweb [50] |
| R8 | DO | Meta Muse (a personal agent) "keeps 24% of installers at day 14, only five points behind ChatGPT"; 7.5 minutes a day; about 2.9 million US daily users by mid-October. | Similarweb, Oct 29, 2026 | Similarweb [51] |
| R9 | DO (secondary) | Muse: 30% retained at day 7, 23% at day 14 (search excerpt, page not read). Differs by a point from R8. | eMarketer, 2026 | eMarketer [52] |
| R10 | DO (secondary) | AI apps overall: Day 1 6.1%, Day 7 2.0%, Day 14 1.2%, Day 30 0.7%; "general AI apps" Day 1 9.3%. | Adjust data Jan to Sep 2026, via ASO World, Nov 25, 2026. The Adjust page's charts could not be read. | ASO World [53]; Adjust [54] |
| R11 | DO (secondary) | After 12 months AI apps keep 21.1% of annual subscribers vs 30.7% for all apps. | RevenueCat, 115,000+ apps, via ASO World | ASO World [53] |
| R12 | DO (vendor) | Poke: "more than 100 million messages" in three months; "hundreds of thousands" of users. | Cognition statement, Jul 24, 2026 | TechCrunch [23] |
| R13 | DO (vendor) | Poke beta: 6,000+ users sent "more than 200,000 messages each month". | Sep 15, 2025 (secondary) | Observer [24] |
| R14 | BET | Poke investor says beta users showed "impressive retention"; no figure given. | General Catalyst, 2025 | [25] |
| R15 | BET | Duet "asks about a third less often before starting email, calendar, and document-related work" than in research preview. This counts approvals, not retention. | Anthropic, Dec 10, 2026 | [4] |
| R16 | DO (study) | 14-day study, 12 participants, proactive agent with regular check-ins: some participants "resisted or disengaged"; problems named were "rigidity, premature turn-taking, and overpromising". | CHI 2026 | arXiv [55] |
| R17 | DO (study) | Five-day field study, 15 developers: well-timed proactive suggestions needed 45.4 s to interpret vs 101.4 s for reactive ones. | IUI 2026 (search excerpt, page not read) | ACM [56] |

Not found despite searching: any retention, daily-active or open-rate figure for Claude Duet, ChatGPT dots, Gemini agent, Lindy, Manus, OpenClaw, Hermes, MausBot, OpenBot or Raycast automations; any number for how many users opened a morning brief or Pulse; any Sensor Tower figure on an agent product.

## Table 5: what the sources say drives daily return

No source measures it. These are the statements found.

| Statement | Tag | Source |
|---|---|---|
| Duet's launch post puts the morning brief first, and the "Start each day a step ahead" section is built on it. Customers quoted: "It's my primary surface throughout the day" (Pave); "follow-ups…get picked up" (Snyk). | BET (vendor-picked quotes) | [4] |
| Duet's tutorial: "Start with one small task…Pick something that is already on your list today." Also: "Ask what it could take on" and it suggests tasks from your own mail and calendar [3]. | BET | [3] |
| Poke's CEO: people asked it for medication reminders and "tell me every morning if I need a jacket or not"; "people just like the personality and the humanness of it". The company then widened to general use. | SAY (founder on users) | [21] |
| Poke's acquirer: "it's proactive, it knows you, and it's fun to talk to." | BET | [23] |
| OpenAI replaced the standalone Pulse digest with scheduled tasks: "you can keep getting daily updates". No reason was given on the pages read. | BET | [9][10] |
| Gemini: stays "quiet unless something is worth the nudge". Google also says the daily brief is "moving into your ongoing agent chat" and users who have not used it regularly may see Agent instead. | BET | [12][14] |
| Duet's tutorial: "This could have waited until the morning brief"; users are told to say what they want "more or less of". Vendor says the research preview "occasionally raised things that didn't need your attention". | BET | [3][4] |
| Similarweb on Muse: "For an agent, watch task completion, repeat usage, and retention before you watch session length." | Analyst opinion | [51] |
| a16z: "the primary battle against apathy"; Muse's early traction "pales next to" Threads. | Analyst opinion | [48] |
| Menlo: agent users are far more likely to use AI daily (63%). This is correlation among people who already pay (92% of agent users). | SAY | [47] |

## Findings

1. **Mail and calendar come first.** D, G, K, L all connect them before anything else [3][14][22][26]. The brief in D, G and L is built from them [1][12][29].
2. **A morning message is the common first proactive act.** D ships it on by default; G and L ship it; C asks the user to set it; Pulse (a standalone brief) was retired after about nine months [8][10]. No data says whether the brief or something else brings people back.
3. **Phone channel is where the new products sit.** K, L and C text (iMessage, SMS, RCS); D and G push to a phone app; a16z calls iMessage "the channel du jour" [48]. The open-source and desktop products (O, H, B, N, R) either need the computer on or need a chat app wired in by the user [33][38][42][46].
4. **Cloud runners keep working when the user is away; local ones do not.** D, C, G, K, L, M run in the cloud. O, H, B, N, R depend on one machine staying on [Table 3].
5. **Approvals are designed to follow the user.** D brings an approval back later; N shows a spending-limit card on mobile but asks the user to answer on a computer or in Slack [1][43].
6. **Interruption cost is named by vendors.** D cut routine approvals by about a third and says it times messages [4]; G promises quiet [12]; a CHI study of 12 people saw "premature turn-taking" and disengagement [55].
7. **Retention is low for the category and rising for the leaders.** AI apps keep 0.7% at day 30 in Adjust data (secondary) [53], while Claude's six-month cohort retention rose from 25.8% to 45% [50]. Agents are early-adopter products; a16z: "still largely an early power user game" [48].
8. **Limits can switch off the habit feature.** D pauses the brief and check-ins at the plan limit [1]; Poke background automations need Pro [19]; C raised and may lower the daily limit [6].

## Sources

1. Claude Help Center, "Get started with Claude Duet", updated Dec 2026: https://support.claude.com/en/articles/17631495-get-started-with-claude-duet
2. Claude Help Center, "Install and use Claude Duet for Mac": https://support.claude.com/en/articles/18942477-install-and-use-claude-duet-for-mac
3. Claude Academy, "Use Claude Duet to proactively handle your everyday tasks": https://academy.claude.com/tutorials/use-claude-duet
4. Anthropic, "Work has a new rhythm with Claude Duet", Dec 10, 2026: https://claude.com/resources/articles/claude-duet-waitlist-lifted
5. Anthropic, research-preview post: https://claude.com/resources/articles/claude-duet
6. OpenAI Help Center, "Getting started with your dot": https://help.openai.com/en/articles/20001530-getting-started-with-your-dot
7. OpenAI, "Bringing dots to more people in ChatGPT", Dec 2, 2026: https://openai.com/index/bringing-dots-to-more-people-in-chatgpt
8. OpenAI, "Introducing ChatGPT Pulse", Sep 25, 2025: https://openai.com/index/introducing-chatgpt-pulse/
9. OpenAI Help Center, "ChatGPT Pulse" (read as a search excerpt: "Pulse is being sunset as proactive updates move into scheduled tasks"; page fetch returned 404): https://help.openai.com/articles/12293630-chatgpt-pulse
10. The Verge, "OpenAI is sunsetting Pulse", Jun 17, 2026 (secondary; quotes OpenAI's post on X): https://www.theverge.com/ai-artificial-intelligence/951840/openai-is-sunsetting-pulse-which-showed-you-custom-daily-digests-in-chatgpt
11. OpenAI Help Center, ChatGPT release notes: https://help.openai.com/en/articles/6825453-chatgpt-release-notes
12. Google, "Meet the new Gemini agent": https://gemini.google/overview/agent
13. Google blog, new Gemini agent, Dec 2026: https://blog.google/innovation-and-ai/products/gemini-app/new-gemini-agent/
14. Gemini Apps Help, "Get started with your daily brief": https://support.google.com/gemini/answer/17077455
15. Android Authority, Dec 14, 2026 (secondary): https://www.androidauthority.com/google-gemini-agent-launch-3746276
16. Google blog, "Gemini app launches scheduled actions", Jun 6, 2025: https://blog.google/products-and-platforms/products/gemini/scheduled-actions-gemini-app
17. Poke, get-started page: https://poke.com/get-started
18. Poke Docs, "Welcome": https://poke.com/docs
19. Poke Docs, "Usage & Resets": https://poke.com/docs/usage-and-resets
20. Poke home page: https://poke.com/
21. TechCrunch, "Poke makes using AI agents as easy as sending a text", Apr 8, 2026: https://techcrunch.com/2026/04/08/poke-makes-ai-agents-as-easy-as-sending-a-text/
22. AideDex, "How to get started with Poke", Oct 26, 2026 (secondary; quotes Poke docs and FAQ): https://aidedex.com/guides/how-to-get-started-with-poke
23. TechCrunch, "Why Cognition bought Poke", Jul 24, 2026: https://techcrunch.com/2026/07/24/why-cognition-bought-poke-ai-personality-is-becoming-a-competitive-advantage
24. Observer, Sep 15, 2025 (secondary): https://observer.com/2025/09/startup-interaction-launch-ai-message-assistant/
25. General Catalyst, "Seeding the Future with The Interaction Company of California" (read as search excerpt): http://generalcatalyst.com/stories/seeding-the-future-with-the-interaction-company-of-california
26. Lindy Docs, "Set up Lindy": https://www.lindy.ai/docs/teammate/setup
27. Lindy Docs, "Quickstart": https://docs.lindy.ai/start-here/quickstart and https://www.lindy.ai/docs/start-here/quickstart
28. Lindy Docs, "iMessage & SMS": https://docs.lindy.ai/features/imessage-sms
29. Lindy Docs, "Routines": https://docs.lindy.ai/teammate/routines
30. Lindy Docs, "Templates" (not read beyond the search excerpt): https://docs.lindy.ai/fundamentals/lindy-101/templates
31. Manus Docs, "Get started with Manus": https://manus.im/docs/introduction/quickstart
32. Manus Docs, "Automations": https://manus.im/docs/automations
33. OpenClaw Docs, "Quick start": https://docs.openclaw.ai/start/quickstart
34. OpenClaw Docs, "Onboarding": https://docs.openclaw.ai/start/onboarding
35. OpenClaw Docs, "Agent bootstrapping": http://docs.openclaw.ai/start/bootstrapping
36. OpenClaw Docs, "Heartbeat migration": https://docs.openclaw.ai/gateway/heartbeat
37. Hermes Agent Docs, "Quickstart": https://hermes-agent.nousresearch.com/docs/getting-started/quickstart
38. Hermes Agent Docs, "Messaging Gateway": https://hermes-agent.nousresearch.com/docs/user-guide/messaging
39. Hermes Agent Docs, "Scheduled tasks (cron)": https://hermes-agent.nousresearch.com/docs/user-guide/features/cron
40. OpenMausBot Docs, "Create your first bot": https://docs.openmausbot.com/docs/getting-started/first-bot
41. OpenMausBot repo, "Welcome flow and guided tour": https://github.com/milind-soni/OpenMausBot/blob/main/docs/verification/onboarding.md
42. MausBot, download page: https://mausbot.com/download
43. CopilotKit OpenBot repo, `docs/using-openbot.md`: https://github.com/CopilotKit/OpenBot/blob/main/docs/using-openbot.md
44. openbot.run, "How to Use OpenBot", Sep 12, 2026: https://openbot.run/guides/openbot-101
45. openbot.run, download page: https://openbot.run/download
46. Raycast Manual, "Automations": https://manual.raycast.com/ai/automations
47. Menlo Ventures, "2026: The State of Consumer AI", Sep 16, 2026: https://menlovc.com/perspective/2026-the-state-of-consumer-ai/
48. a16z, "The Top 100 Gen AI Consumer Apps, 7th Edition", Oct 5, 2026: https://a16z.com/100-gen-ai-apps-7/
49. Similarweb, "Claude vs. ChatGPT: 2026 Data Comparison": https://aisearch.similarweb.com/blog/claude-vs-chatgpt
50. Similarweb, "Anthropic IPO: What Claude's Web and App Data Show", Sep 24, 2026: https://www.similarweb.com/blog/investor/stock-market/anthropic-ipo/
51. Similarweb, "Muse app breakdown", Oct 29, 2026: https://www.similarweb.com/blog/insights/ai-news/muse-app-breakdown/
52. eMarketer, "Meta's Muse draws millions of users" (secondary; search excerpt): https://www.emarketer.com/content/meta-muse-draws-millions-of-users-become-daily-ai-destination
53. ASO World, "AI App Retention 2026", Nov 25, 2026 (secondary; reports Adjust and RevenueCat): http://marketingtrending.asoworld.com/en/discover/ai-apps-grew-installs-14-in-2026-but-only-0-7-of-users-make-it-to-day-30
54. Adjust, "The state of AI apps in 2026", Nov 13, 2026 (primary; charts not readable): https://www.adjust.com/blog/ai-app-trends-2026
55. Abbas et al., "Having Lunch Now", CHI 2026 (abstract): https://arxiv.org/abs/2509.24073
56. "Developer Interaction Patterns with Proactive AI: A Five-Day Field Study", IUI 2026 (search excerpt): https://dl.acm.org/doi/10.1145/3742413.3789148

## Not checked

- Claude Duet's "Get started" page lines 301-484 (country list) and the Reuters launch story (blocked, HTTP 401).
- OpenAI's Pulse help page body (404 on fetch; used the search excerpt) and the reason for retiring Pulse. The scheduled-tasks release note was seen only in a search excerpt ("tasks cannot run more than once per hour, and unattended tasks may automatically pause after a period of inactivity"); it did not match when the page was read, so it is not used above.
- Gemini scheduled actions help page (limits, number of active actions); only the June 2025 launch post and the daily brief help page were read.
- Poke FAQ in full, Poke "recipes" docs, and the first message Poke sends; the first-run order for K is from a secondary write-up [22] plus the primary get-started page [17].
- Lindy "Templates" and "Home" pages; Lindy's template list; whether the daily brief routine is on by default.
- Manus mobile app and notification behavior; whether Manus sends any message on its own without a user-made automation.
- What OpenClaw's default monitor does; OpenClaw's phone apps beyond the pairing line.
- Hermes Desktop first run; the `hermes setup --portal` flow.
- openbot.run routines in full; the open.bot mobile app's own onboarding.
- Sensor Tower: searched, found no agent-specific retention figure. Adjust's chart values could not be read; ASO World's table was used instead and is secondary.
- Whether Similarweb's Muse day-14 retention (24%) and eMarketer's (23%) use different cohorts.
- Menlo's full methodology and a16z's YipitData panel notes beyond the quoted lines.
- Other agents named by a16z (Instinct, Tomo, Town, Muse, Grok Bot) apart from Muse and Instinct figures quoted above.
- Academic work on notification fatigue, daily-brief engagement or agent retention beyond the two papers above; the CHI paper body (blocked by bot protection) and the IUI paper body.
- Any Reddit, Hacker News or forum thread on why people stopped using a personal agent (that belongs to the barriers file).

## What this says people need first

1. **"Let me start talking now; ask me one thing, not twenty."** Rests on T1 rows H, O, K, B, D, N (one question, "Set up later", chat opens with a setup list, reuse of an existing login). Strength: **medium** (BET only; no conversion data).
2. **"Tell me each morning what needs me, from my mail and calendar."** Rests on T1 D, G, K, L (mail and calendar first), T2 D, G, L (brief shipped), T2 C (Pulse retired), Table 5 (Poke "jacket" reminders). Strength: **medium** (four vendors bet on it, one retired a standalone version, no brief-level retention number found).
3. **"Reach me on my phone, in the chat app I already use."** Rests on T2 D, G, K, L, C (push, iMessage, SMS, RCS), T3 B, N (phone as remote only), R12, a16z "channel du jour" [48]. Strength: **strong** for the channel itself (ten of eleven products offer some phone route; Raycast was not checked for one; Poke reports 100M messages in three months), **weak** for any retention effect.
4. **"Keep working when my laptop is closed."** Rests on T3 D, C, G, K, L, M (cloud) against O, H, B, R (machine must be on), R3 (a16z: use is wide, not deep). Strength: **medium** (design contrast is clear; no user study on it).
5. **"Don't spam me; only ping when it matters, and let me say what to skip."** Rests on T2 G ("quiet unless"), R15 (a third fewer approvals), Table 5 (Duet "more or less of"), R16 (CHI: disengagement, premature turn-taking). Strength: **medium**.
6. **"Let me approve from my phone, and don't stall the whole job while I'm away."** Rests on T3 D (approval returns later), T3 N (mobile shows the card, answer elsewhere), T3 R (run pauses and waits). Strength: **medium** (vendor design only).
7. **"Start with one small thing I already do, then repeat it on a schedule."** Rests on T1 L ("one job you already do"), D (small task; "what could you take on"), N (suggested first task), R (Browse Examples), M and H (schedules by chat). Strength: **medium**.
8. **"Know me from the first message."** Rests on T1 D (memory and connectors carry over), G (Memory required for the brief), C (memory from ChatGPT), L (first text uses mail and calendar), O (birth sequence), Table 5 (Poke "knows you"). Strength: **medium** (nearly every vendor bets on it; no number links it to return).
