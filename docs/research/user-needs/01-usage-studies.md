# User needs 01: what people use AI assistants for, and what they hand off

People mostly use AI to ask, write and look things up, mostly outside work; they will hand off boring admin and low-stakes shopping, but most stop at spending money or acting for them without a look, and approval fatigue sets in once they trust the tool.

Part of the user-needs research that feeds the ranked feature specs. Today is 2026-12-21. Terms follow [`GLOSSARY.md`](../../../GLOSSARY.md). Bate itself is not studied here.

## How to read this file

Every row is tagged by what kind of evidence it is.

| Tag | Meaning |
|---|---|
| **DO** | Usage logs or panel data: what people actually did. |
| **SAY** | Surveys and interviews: what people say they want or accept. |
| **BET** | A vendor's own product choice or claim: what companies think people will want. |

Notes that apply to all tables:

- Labels differ between studies, so shares are not comparable across rows. Each study classifies its own way.
- Most DO data is from one vendor's own logs, about that vendor's own users. Anthropic's survey sample leans to computer and management jobs ([Anthropic, Jun 2026](https://www.anthropic.com/research/economic-index-june-2026-report)). Epoch's panel is older and more college-educated than ChatGPT users overall ([Epoch, Oct 2026](https://epoch.ai/latest/introducing-the-chatgpt-usage-explorer)).
- Much "trust to act" SAY data comes from payment and identity companies that sell to agent commerce. Their question wording differs a lot (see table 3). Treat each number as one wording, not a law.
- A number marked "derived" is my arithmetic from the study's numbers.

## What was studied

| Group | Studies read (primary) | Kind |
|---|---|---|
| Usage logs, chat | OpenAI "How People Use ChatGPT" (NBER 34255, Sep 2025); OpenAI Signals individual data (page updated Oct 26, 2026); Anthropic Economic Index (Mar, Jun, Dec 2026); Microsoft Copilot Usage Report (Dec 2025); Google ATLAS 2.0 (Dec 2026); Epoch ChatGPT usage explorer (Oct 2026) | DO |
| Usage logs, agents | OpenAI "The Shift to Agentic AI: Evidence from Codex" (2026); OpenAI Enterprise Signals (Dec 2026); Anthropic "Measuring AI agent autonomy" (Feb 2026); Anthropic Cowork usage (May 2026 sample) | DO |
| Surveys of use | Pew (Feb 2026, n=5,119); Menlo Ventures consumer AI (2025 and 2026); Epoch/Ipsos polling | SAY, DO (self-report) |
| Surveys of wants | Stanford WORKBank; Anthropic Interviewer (81K, 490K); Anthropic Economic Index survey | SAY |
| Surveys of trust to act | Ping Identity, Okta/Harris Poll, Adyen/Censuswide, Nuvei, Accenture, Blackbox/Sumsub | SAY |
| Market lists | a16z Top 100 consumer apps, 7th edition (Oct 2026) | DO (traffic, card spend), BET |
| Product docs | OpenAI Dots help pages; Gemini Live agent post; Claude Code auto mode post | BET |

## 1. Task categories by share of use, per study

All shares are of conversations or messages in that study, unless stated.

| Study (kind, who, when, size) | What it classifies | Top categories and shares | Link |
|---|---|---|---|
| OpenAI / NBER (DO; consumer ChatGPT Free, Plus, Pro; sample ~1.1M conversations, May 2024 to Jun 2025; the OpenAI post says 1.5M) | Topic | Practical Guidance ~29%; Seeking Information ~24%; Writing ~24% (down from 36% in Jul 2024); Multimedia just over 7%; Technical Help ~5% (down from 12%). The first three together ~77%. Tutoring 10.2% of all messages; computer programming 4.2%. | [paper](https://www.nber.org/papers/w34255), [PDF](https://cdn.openai.com/pdf/a253471f-8260-40c6-a2cc-aa93fe9f142e/economic-research-chatgpt-usage-paper.pdf) |
| Same | Intent | Asking 49%, Doing 40%, Expressing 11%. For work messages in Jul 2025, Doing is 56%, and nearly three-quarters of that is writing. | [OpenAI post](https://openai.com/index/how-people-are-using-chatgpt/) |
| Same, work messages only | Topic | Writing ~40%; Practical Guidance 24%; Technical Help just over 10%. Two thirds of Writing is changing text the user supplied, not new text. | paper, section 4 |
| Google ATLAS 2.0 (DO; Gemini app and AI Mode, 60M de-identified interactions, 151 countries; Aug 29 to Sep 25, 2026) | Life activity (American Time Use Survey tiers) | Socializing and leisure 26.2%; Education 16.9%; Household activities 14.5%; Personal care 10.6%; Consumer purchases 7.8%; Professional and personal care services 4.4%; Work 9.7%. Household, personal care, purchases and services together 37.3%. | [PDF](https://ai.google/static/documents/GoogleATLAS2.0.pdf) |
| Same, work only | Work activity | 250 of 2,083 work activities make 73% of work use; they appear in 78% of jobs but cover half of a job's activities in only 11% of jobs. | same PDF |
| Anthropic Claude.ai (DO; 1M sampled conversations; Feb 2026) | Job task (O\*NET) | Computer and math tasks 35% of conversations. Top 10 tasks 19% of traffic (24% in Nov 2025). Rise in sports, product comparison, home maintenance questions. | [Mar 2026 report](https://www.anthropic.com/research/economic-index-march-2026-report) |
| Anthropic chat and Cowork (DO; sample mid-May to early Jun 2026) | Output ("artifact") | Explanations 17%; documents and reports 15%; guidance 11%. Code and technical work about one sixth. Personal conversations mostly end in explanations (25%) and recommendations (22%); work ones in documents (20%) and email drafts (7%). | [Jun 2026 report](https://www.anthropic.com/research/economic-index-june-2026-report) |
| Anthropic Cowork (DO; 1.2M sessions, 600K+ organizations, May 11 to 31, 2026) | Kind of work | Business process and operations 33.4%; content creation 16.4%; software development 8.7%; DevOps 7%; research 6.4%; data analysis 5.8%; document processing 4.1%; sales ops 4%; **personal assistance 3.8%**; meeting intelligence 1.8%. | [Anthropic](https://claude.com/resources/articles/how-people-are-using-claude-cowork) |
| Anthropic public API (DO; 998,481 tool calls) | Domain | Software engineering nearly 50% of agent tool calls. 80% of calls from agents with a safeguard; 73% with a human in the loop; 0.8% of actions look irreversible (for example, an email to a customer). | [Anthropic](https://anthropic.com/research/measuring-agent-autonomy) |
| Microsoft Copilot (DO; consumer only, 37.5M conversations, Jan to Sep 2025) | Topic and intent, ranked, no shares published | Topics 1 to 5: Technology; Work and Career; Health and Fitness; Language learning; Society, Culture, History. Intents 1 to 5: Searching; Advice; Creating; Learning; Technical Support. On phones, Health and Fitness is the top topic in every hour. | [arXiv 2512.11879](https://arxiv.org/abs/2512.11879) |
| Pew (SAY; US adults, n=5,119, Feb 17 to 23, 2026): "ever use chatbots to…" | Self-reported use, by age 18-29 / 30-49 / 50-64 / 65+ | Search for information 54 / 53 / 37 / 20%; tasks at work (employed) 41 / 43 / 29 / 18%; create or edit images or video 34 / 34 / 18 / 5%; fun 33 / 36 / 20 / 7%; diet and fitness 30 / 25 / 14 / 7%; medical advice 27 / 25 / 17 / 11%; emotional support 20 / 13 / 4 / 2%; news 15 / 17 / 13 / 8%; companionship 7 / 6 / 2 / 1%. | [Pew](https://www.pewresearch.org/internet/2026/06/17/how-opinions-and-use-of-ai-differ-by-age) |
| Menlo 2025 (SAY; report dated Jun 26, 2025; "over 5,000" US adults) | Activities done with AI in the last six months | Writing emails 19%; to-do lists, research, writing support 18% each; meal planning 16%; expenses, notes, images 15% each; health questions 14%. No single task over 19%. | [Menlo 2025 PDF](https://menlovc.com/wp-content/uploads/2025/11/menlo_ventures_consumer_ai_report-2025.pdf) |
| Menlo 2026 (SAY; Morning Consult, n=5,067 US adults, Jul 2026) | Same | Research a topic of personal interest 26% (most common). Of people doing the task, share who use AI: writing support 61%, coding 58%, school or work help 56%, images 53%, slides 52%, games 52%. Paying bills 23%, staying in touch 25%, navigating healthcare 23%. Of AI users who use AI for email: drafting 47%, editing 44%. | [Menlo 2026](https://menlovc.com/perspective/2026-the-state-of-consumer-ai/) |
| a16z (DO and BET; early user group chats about agents, n=1,502, Sep 2026) | What agent users discuss | Most discussed task domain: coding and technical automation. | [a16z 7th ed.](https://a16z.com/100-gen-ai-apps-7/) |

What the table says:

- Chat use is mostly asking and writing. DO.
- Doing something in another app is not a top category in any chat study above. DO.
- "Personal assistant" work is thin in logs: 3.8% of Cowork sessions, and not a category in the OpenAI or Google chat splits. It is a row that is likely to grow, since the agent products that do it launched in 2026 (see table 5). [INFERENCE]
- The first agent products serve developers: nearly half of API agent calls are software; Codex is "anchored in software production" ([OpenAI Codex paper](https://cdn.openai.com/pdf/5d1e1489-21c0-43e4-9d42-f87efdbf0082/the-shift-to-agentic-ai-evidence-from-codex.pdf)).

## 2. Tasks people want handed off, and tasks they want to keep

| Source (kind, who, when) | Want handed off | Want to keep | Why they say so |
|---|---|---|---|
| WORKBank, Stanford (SAY; 1,500 workers, 844 tasks, 104 occupations, Jun 2025) | For 46.1% of tasks, workers have a positive attitude to agent automation (score above 3 of 5). Top tasks by score are clerical: scheduling client appointments (5.00), keeping files and logs, converting file types, calculating revenue and expenses, storing documents. | In Arts, Design and Media only 17.1% of tasks get a positive rating. 45.2% of occupations prefer "equal partnership" (H3) with the agent. Workers generally prefer more human involvement than experts think is needed. | Reasons for wanting automation: free time for high-value work 69.38%; repetitive 46.6%; quality improvement 46.6%; stressful 25.5%. Of the 28.0% who voiced worry: distrust of accuracy 45.0%, job loss 23.0%, loss of human qualities 16.3%. [arXiv](https://arxiv.org/abs/2506.06576) |
| Same | 41.0% of Y Combinator company-task mappings sit in the "low priority" or "red light" zones, so startup effort and worker desire differ. | | Same |
| Anthropic Interviewer, 81K (SAY; 80,508 Claude users, 159 countries, one week of Dec 2025; not representative) | Professional excellence (AI handles routine tasks) 18.8%; life management ("handled the mental load", schedules, executive function) 13.5%; time freedom (time back from work and chores) 11.1%. | Personal transformation 13.7%, learning 8.4%, creative expression 5.6% are things people want to do with AI, not hand off. | One quote: "If AI truly handled the mental load… it would give me back something priceless: undivided attention." Concerns include unreliability 26.7% (hallucination, "verification burden defeating the purpose"). [Anthropic](https://www.anthropic.com/features/81k-interviews) |
| Anthropic Interviewer, 490K (SAY; 490,074 Claude users, 180 countries, Sep 29 to Oct 7, 2026) | | Asked what AI should leave untouched, people most often named jobs, friendships and the arts; many worried about losing the ability to think for themselves. | [Anthropic](https://institute.anthropic.com/your-thoughts-on-ai/analysis/) |
| Anthropic Economic Index survey (SAY; about 9,700 linked respondents; Apr to Jun 2026; skews to computer and management jobs) | Close to 6 in 10 expect AI to do a higher share of their tasks entirely alone in 12 months; over a third expect "most or nearly all". Dec 2026 follow-up: AI could do 44% of work tasks alone, up from 36% in April. | Experienced workers say AI lacks judgment, context and relationship skills. | Average hope is for collaboration: preserve meaningful work, automate drudgery. [Jun 2026](https://www.anthropic.com/research/economic-index-june-2026-report), [Dec 2026](https://www.anthropic.com/research/economic-index-december-2026-report) |
| Menlo 2026 (SAY; n=5,067, Jul 2026) | Shopping: of AI shoppers, 50% compared prices, 43% narrowed a shortlist, 37% decided on its recommendation, 26% let AI complete a purchase. | Health: 63% prefer a human for a diagnosis, 19% AI; 61% vs 19% for mental health. Learning: 67% want an explanation, 29% want the answer only. | Low use for bills, staying in touch, healthcare: "each of these jobs touches money, institutions, personal information, or relationships — areas where getting it wrong is expensive and hard to reverse" (Menlo's reading, not respondents' words). Asked what they might use AI for next, paying bills and staying in touch ranked near the bottom. |
| Menlo 2025 (SAY; mid 2025) | Routine, repetitive, cognitive tasks. | "The more personal, contextual, or physically grounded an activity is, the harder it is to automate". | Menlo's reading; fewer than one in five use AI for chores, bills, organizing their day. |
| Ping Identity (SAY; 11,000 consumers in 12 countries; Oct 2026) | 31% would let AI make lower-stakes decisions alone, such as scheduling appointments or picking products. | 71% worry an agent could misrepresent their personality or values. 33% would give an agent read access to their main email even if it saved five hours of admin a week. | 47% say constantly checking an agent's work worries them more than the agent making a mistake. [Ping](https://press.pingidentity.com/2026-10-06-Ping-Identity-Survey-Finds-AI-Trust-Changes-When-Assistance-Turns-to-Action) |

What the table says:

- Handed off: repetitive records, scheduling and shopping legwork, first drafts. Kept: judgment, creative work, health and relationships. SAY, and the sources agree.
- The reason given most is time back, not cost. SAY.
- A gap sits between what workers want automated and where products go: see the WORKBank 41.0% row. BET against SAY.

## 3. Trust and willingness, by kind of action

Each row is one study with its own wording. "Without a look" means without approving that action first.

| Action | Number | Study (kind, who, when, size) | Link |
|---|---|---|---|
| **Read** (give access) | 36% of AI users have given an agent access to email; browser 33%; messaging 31%; cloud storage 29%; calendar 27%; health apps 23%; financial accounts 20%. | Menlo 2026 (SAY, about actual grants; n=5,067, Jul 2026) | [Menlo](https://menlovc.com/perspective/2026-the-state-of-consumer-ai/) |
| Read | 33% willing to give read access to main email inbox, even to save five hours of admin a week. | Ping (SAY; 11,000, 12 countries, Oct 2026) | [Ping](https://www.pingidentity.com/en-us/docs/assets/4423-2026-consumer-survey-ai-trust) |
| Read / find | 78% trust an agent to find the best deal; 71% comfortable letting AI search travel; 69% compare options. | Okta/Harris Poll (10,000+ adults, 9 countries, Dec 2026); Nuvei (US, travel, 2026; sample size not on the page text) | [Okta](https://www.okta.com/newsroom/articles/shoppers-want-ai-agents-to-hunt-for-holiday-deals-but-theyve-got-concerns), [Nuvei](https://www.nuvei.com/posts/ai-travel-report-2026) |
| **Draft** | 47% of AI-for-email users draft with AI; 44% edit. 56% of consumers are comfortable with low-stakes support (27%) or recommendations (29%). | Menlo 2026 (DO-like self-report); Ping | Menlo, Ping |
| **Send** | 32% of AI users have let AI act for them at least once without final sign-off (purchase, send an email or work in a connected account). | Menlo 2026 (SAY, past behavior) | Menlo |
| Send | One engineering team set auto mode so it does not approve actions that message other people: "I personally don't like Claude to just act on my behalf when I'm communicating with another person." (customer quote, anecdote) | Anthropic auto mode post, Aug 7, 2026 (BET, one customer) | [Anthropic](https://claude.com/blog/auto-mode-in-production) |
| Send | OpenAI's agent "Dots": proactive research cannot send messages to others; "approving one message does not give your dot ongoing permission". Advance approval allowed for sending recurring messages. | OpenAI help (BET) | [OpenAI](https://help.openai.com/en/articles/20001529-dots-privacy-security-and-safety-faqs) |
| **Pay** | Only 36% trust an agent to finish checkout without review; 57% refuse to give any payment detail to an agent; 72% think agent shopping raises identity theft risk. | Okta/Harris (SAY; 10,000+, Dec 2026) | Okta |
| Pay | Comfort in travel, US: book after approval 52%; pay after approval 47%; buy within a set budget 44%; auto-rebook 41%; purchases without approving each one 40% (Gen Z 59%, Millennials 52%, Gen X 35%, Boomers 13%). 77% want a spend cap and 77% approved categories. | Nuvei (SAY; US, 2026) | Nuvei |
| Pay | Allowed to buy with no prior approval: groceries 22%, household essentials 22%, takeout 20%, pet supplies 16%; flights, hotels 13%; luxury 7.5%. Under-30s: 30% groceries. | Adyen/Censuswide (SAY; 11,000 consumers, Nov 2026) | [Adyen](https://www.adyen.com/press-and-media/adyen-research-young-shoppers-trust-ai-to-shop-on-behalf) |
| Pay | 42% would let an agent spend $100 or less; 22% would allow no transaction; average routine limit US$200. Only 3% are comfortable with routine actions or transactions without final approval (press release wording). | Ping (SAY) | Ping |
| Pay | 26% of AI shoppers let AI complete a purchase. | Menlo 2026 | Menlo |
| Pay (high framing) | "Nearly three in four (74%) would trust a personal AI agent more than their best friend to make a purchase on their behalf." | Accenture (SAY; 25,590 consumers, 16 countries, Jan 7 to 22, 2026) | [Accenture PDF](https://www.accenture.com/content/dam/accenture/final/accenture-com/document-fy26/q4/Accenture-Consumer-Pulse-2026.pdf) |
| Any action | 77% want human approval before an agent acts; 47% want to approve every financial transaction; 44% would confine an agent to limited actions in chosen apps; 55% would keep using an agent after a mistake but only for non-financial tasks, 14% would quit. | Blackbox/Sumsub (SAY; n=1,050, China, Hong Kong, Taiwan; 2026, month not on page) | [Blackbox](https://www.blackbox.com.sg/perspectives/the-delegation-contract-how-consumers-structure-trust-in-ai-agents) |
| **Delete** | Consumer survey numbers: **not found.** Searched "survey comfortable AI agent deleting files" and related terms (Dec 2026). The only evidence is design: Dots "may require approval each time" for permanent deletion, and Anthropic found 0.8% of public-API agent actions look irreversible. | OpenAI help; Anthropic | OpenAI, [Anthropic](https://anthropic.com/research/measuring-agent-autonomy) |
| Oversight over time (DO) | New Claude Code users use full auto-approve in about 20% of sessions; after about 750 sessions, over 40%. Interrupts rise from 5% of turns to about 9%. Default asks for approval each action. | Anthropic (Feb 2026; Claude Code, mostly software; users after Sep 19, 2025) | Anthropic |
| Oversight over time (BET) | Auto mode "is now the default"; Claude works 9x longer between interruptions; engineers "hated babysitting approval prompts". | Anthropic (Aug 7, 2026) | Anthropic auto mode post |

What the table says:

- Trust falls as the action moves from reading to spending. Every study with both ends shows a gap of 30 to 40 points between "find" and "finish". SAY.
- Wording changes the answer a lot: Accenture 74% for "trust over a friend", Okta 36% for "checkout without review", Ping 3% for "routine transactions without final approval". These are not the same question, and Ping's 31% for "lower-stakes decisions alone" sits beside its own 3%. Do not quote one number alone.
- Past behavior is further along than stated comfort: 32% of Menlo AI users already let AI act without final sign-off, many "don't think of this as using an agent". DO (self-reported).
- People who watch an agent long enough approve less and interrupt more. This is the strongest DO row for approvals, but it is from developers.

## 4. Personal versus work use

| Study | Work | Personal | Other | Notes |
|---|---|---|---|---|
| OpenAI (DO; consumer plans; messages per day) | Jun 2024: 47% (213M of 451M). Jun 2025: 27% (716M of 2,627M). | Jun 2024: 53%. Jun 2025: 73%. | | Work messages grew, non-work grew faster. [paper](https://www.nber.org/papers/w34255) |
| Google ATLAS 2.0 (DO; Gemini app, AI Mode; Aug 29 to Sep 25, 2026) | 9.7% | 90.3% (86.5% in Apr 2026; samples not 1:1 comparable) | | Excludes Workspace, AI Overviews, agentic coding, enterprise API. |
| Anthropic Claude.ai (DO) | 46% in Nov 2025 and Feb 2026 (derived: 100 minus personal minus coursework) | Nov 2025: 35%. Feb 2026: 42%. | Coursework 19% then 12% | Some drop is winter break; new casual signups from Feb. [Mar 2026](https://www.anthropic.com/research/economic-index-march-2026-report) |
| Anthropic chat and Cowork (DO; mid-May to early Jun 2026) | | About 35% on weekdays; just under 50% on weekends | | Personal shifts to emotional support, medical, investment advice on weekends. Claude Code and API have lower personal rates. [Jun 2026](https://www.anthropic.com/research/economic-index-june-2026-report) |
| Anthropic, tenure (DO) | | Users of 6+ months have 10% fewer personal conversations | | Heavier users drift to work tasks. |
| Microsoft Copilot (DO; consumer accounts only, Jan to Sep 2025) | "Work and Career" is topic 2 overall and appears on desktop in business hours | Health and Fitness top on mobile at all hours | | Enterprise sign-ins excluded, so work use on consumer accounts is "permeable". |
| Pew (SAY; Feb 2026) | Employed adults using chatbots for work tasks: 41% (18-29), 43% (30-49), 29% (50-64), 18% (65+) | Search 54/53/37/20% | | Share of all users is not given in the page text. |
| Menlo 2026 (SAY; Jul 2026) | About 20% of payers have an employer or school paying | 48% pay fully themselves; 34% have family or a friend paying | | 22% of consumers use a general assistant daily. |
| OpenAI Signals, individual (DO; Sep 2026 messages) | Not found in page text (charts only) | | | [Signals](https://openai.com/signals/data/) says technical help and writing arise more at work. |

What the table says:

- Three large DO studies (OpenAI, Google, Anthropic) agree that most consumer chat is not work: 73%, 90.3%, and 54% of Claude.ai (derived: personal plus coursework). The share grows over time.
- Work use is heavier among younger employed adults (Pew: 41% and 43% under 50 vs 18% at 65+) and among long-tenure Claude users (10% fewer personal conversations after six months).
- Agent products are measured mostly in work settings (Cowork, Codex, Enterprise Signals). Personal-agent data is only in vendor claims (table 5).

## 5. What vendors bet on, and feature-use numbers

These rows show what is already built and how much it is used. A launch is not demand.

| Feature | Number | Kind and source |
|---|---|---|
| Agents, consumer | 41% of AI users have tried an agent, 24% use one regularly, 72% know of them. Agent users: 92% pay for AI; 63% use AI daily. Payers 65% use an agent; non-payers 13%. | SAY; Menlo 2026 (n=5,067, Jul 2026) |
| Agents, usage | Codex: fewer than 1% of individual ChatGPT-or-Codex users used Codex in the last 28 days; 17.3% of organization users did. | DO; [OpenAI Codex paper](https://cdn.openai.com/pdf/5d1e1489-21c0-43e4-9d42-f87efdbf0082/the-shift-to-agentic-ai-evidence-from-codex.pdf) |
| Agents, enterprise | 76% of enterprise output tokens from Codex, ChatGPT Work and Dots in Nov 2026 (38% six months earlier). | DO; [Enterprise Signals](https://openai.com/signals/enterprise-data/) |
| Scheduled tasks | Regular use (3+ days a week) at typical firms 5%, at frontier firms 10%, at OpenAI 67%. Consumer scheduled-task usage: **not found** (searched OpenAI, Google and Anthropic help and blogs). | DO; Enterprise Signals |
| Connectors (plugins) | Regular use 6% typical firms, 23% frontier firms; over 30% of weekly users had access to a plugin but had not connected it. Individual Codex users: 25.7% used at least one skill in 7 days (Jun 11, 2026). | DO; Enterprise Signals; Codex paper |
| Memory | Usage share: **not found.** Dots draw on ChatGPT Memory, and "you currently cannot view, delete, or directly modify individual dot memories". | BET; OpenAI help |
| Voice | 19% of AI users say voice is their main way, 27% mix voice and typing (46% speak at least some of the time); 25% of users 65+ count it among main ways. Alexa use 32% to 22%, Siri 25% to 20%. | SAY; Menlo 2026 |
| Voice, vendor claim | "In the last six months, the number of people using Gemini Live each day has doubled" (no base number). Gemini Live now continues multi-step tasks across apps after hang-up. | BET; [Google](https://blog.google/innovation-and-ai/products/gemini-app/new-gemini-live-agent) (undated page, listed about a week before 2026-12-21) |
| Phone and chat channels | iMessage "channel du jour" for agents. Meta's Muse reportedly 250,000 daily actives in week one; Instinct reportedly passed 100,000 users in three weeks, invite-only. Founder claim: 40% of users connect a personal credit card within three weeks. OpenAI Dots: text via iMessage or RCS (Pro, US, Oct 2026 beta), email address per dot (Plus, Dec 15, 2026), Apple Watch. | BET and press claims; [a16z](https://a16z.com/100-gen-ai-apps-7/), OpenAI release notes |
| Approvals as product | Dots: password changes and money transfers require the user to take over; permanent deletes may need approval each time; sending recurring messages can be pre-approved; Custom Rules can say "never send emails". | BET; OpenAI help |
| Mix of use | Only 25% of US consumers use AI daily; 4.5% had a paid personal ChatGPT, Gemini or Claude subscription as of Aug 2026 (YipitData). Agent power users resemble big spenders. | DO; a16z |
| Retention | a16z 7th ed.: Claude daily sessions fell in Jul and Aug 2026 and churn rose (YipitData). Retention curves per app: **not read** (see Not checked). | DO; a16z |
| Weekly use | US adults using AI 6 to 7 days a week rose from 8.2% (Mar 2026, n=2,017) to 18.7% (Aug 2026, n=1,016). | SAY; [Epoch/Ipsos](https://epoch.ai/data-insights/near-daily-ai-use-doubled) |
| Heavy tail | Median ChatGPT messages per active panelist 14 (Jan 2023) to 36 (Dec 2025); top 10% of panelists sent 63% of prompts. | DO; Epoch/YouGov panel, 5,000 US users, 8.3M messages |

What the table says:

- Agents already reach a minority of consumers, and that minority pays and uses AI daily. SAY.
- Scheduled tasks, connectors and memory have no consumer usage numbers. The only numbers are enterprise, and they are low outside the vendor's own staff.
- Phones, text, voice and email-to-the-bot are where every large vendor and the agent startups are going. That is a BET with thin DO data behind it.

## What this says people need first

1. **"Take the boring admin off me and give me my time back."** Workers want repetitive, stressful, record-keeping tasks automated, mostly to free time (WORKBank: 46.1% of tasks, 69.38% cite free time). 13.5% want AI to "handle the mental load"; 11.1% want time freedom (Anthropic 81K). Routine email, to-dos and shopping lead everyday use (Menlo 2025 and 2026). Tables 1 and 2. **Strong.**
2. **"Ask me before it spends my money or speaks for me."** Trust drops 30 to 40 points between finding and finishing (Okta 78% vs 36%; Nuvei 71% vs 40%; Adyen groceries 22% vs flights 13%). 71% fear misrepresentation (Ping). One team that auto-approves most things excludes messages to other people (single customer quote). Table 3. **Strong for money; medium for messages** (fewer numbers, one customer quote and vendor defaults).
3. **"Let me approve a kind of thing once, then stop asking."** Experienced Claude Code users go from ~20% to over 40% full auto-approve while interrupting more; 47% of Ping respondents fear constant checking more than mistakes; Dots offer advance approval for recurring messages. Tables 3 and 5. **Medium** (DO data is from developers; consumer evidence is SAY and vendor design).
4. **"Reach me where I am: text, phone, voice, on a schedule."** 46% of AI users speak to AI at least sometimes (Menlo 2026); Gemini Live, Dots (iMessage, RCS, Watch, email) and Muse and Instinct all build this. But consumer scheduled-task usage is not found, and enterprise regular use is 5 to 10% outside OpenAI. Table 5. **Medium on phone and voice; weak on schedules** (heavy vendor BET, no consumer DO numbers).
5. **"Help with my email and calendar."** Writing emails is the top everyday task (19%, Menlo 2025); drafting 47% and editing 44% among email users (Menlo 2026); 36% of AI users gave an agent email access and 27% calendar. Only 33% would give read access to their main inbox even for five hours saved (Ping). Tables 1 and 3. **Medium.**
6. **"Be right, so I do not have to re-check everything."** Accuracy (45%), trustworthiness (40%) and privacy (36%) now rank above ease of use (Menlo 2026). Unreliability is the top concern in the 81K study (26.7%). 45.0% of worried workers cite accuracy (WORKBank). Tables 2 and 3. **Strong.**
7. **"Limit what it can see and spend."** 77% want a spend cap and 77% approved categories (Nuvei); 42% cap at $100 or less and 22% refuse any transaction (Ping); 44% would confine an agent to limited actions in chosen apps (Blackbox); only 12% fully trust organizations with identity data (Ping). Table 3. **Medium** (all SAY, mostly payment-industry surveys).
8. **"Keep the judgment, health and personal calls for me."** 63% want a human for a diagnosis (Menlo 2026); only 17.1% of arts and media tasks get a positive automation rating (WORKBank); workers prefer "equal partnership" in 45.2% of occupations; people name jobs, friendships and arts as things AI should leave alone (Anthropic 490K). Table 2. **Medium.**

## Sources

Usage logs (DO):

1. OpenAI and NBER, "How People Use ChatGPT", Sep 2025. [NBER 34255](https://www.nber.org/papers/w34255), [PDF](https://cdn.openai.com/pdf/a253471f-8260-40c6-a2cc-aa93fe9f142e/economic-research-chatgpt-usage-paper.pdf), [OpenAI post](https://openai.com/index/how-people-are-using-chatgpt/).
2. OpenAI Signals, individual data (updated Oct 26, 2026). https://openai.com/signals/data/
3. OpenAI Signals, enterprise data (Dec 2026). https://openai.com/signals/enterprise-data/
4. OpenAI, "The Shift to Agentic AI: Evidence from Codex" (2026). https://cdn.openai.com/pdf/5d1e1489-21c0-43e4-9d42-f87efdbf0082/the-shift-to-agentic-ai-evidence-from-codex.pdf
5. Anthropic Economic Index: [March 2026](https://www.anthropic.com/research/economic-index-march-2026-report), [June 2026](https://www.anthropic.com/research/economic-index-june-2026-report), [December 2026](https://www.anthropic.com/research/economic-index-december-2026-report) (PDF: https://assets.claude.com/592493d473083d9748ae8b96e9cf84d99c512608.pdf).
6. Anthropic, "Measuring AI agent autonomy in practice" (Feb 2026). https://anthropic.com/research/measuring-agent-autonomy
7. Anthropic, "How people are using Claude Cowork" (May 2026 sample). https://claude.com/resources/articles/how-people-are-using-claude-cowork
8. Microsoft AI, "It's About Time: The Copilot Usage Report 2025", Dec 2025. https://arxiv.org/abs/2512.11879
9. Google, "Useful, Ubiquitous, Uneven: Findings from Google's AI & Economy ATLAS 2.0", Dec 2026. https://ai.google/static/documents/GoogleATLAS2.0.pdf
10. Epoch AI, ChatGPT usage explorer (Oct 1, 2026), built on YouGov. https://epoch.ai/latest/introducing-the-chatgpt-usage-explorer
11. a16z, "The Top 100 Gen AI Consumer Apps, 7th Edition" (Oct 2026). https://a16z.com/100-gen-ai-apps-7/

Surveys and interviews (SAY):

12. Shao et al., "Future of Work with AI Agents" (WORKBank), Stanford, Jun 2025. https://arxiv.org/abs/2506.06576
13. Pew Research Center, "How opinions and use of AI differ by age" (Jun 17, 2026; survey Feb 17 to 23, n=5,119). https://www.pewresearch.org/internet/2026/06/17/how-opinions-and-use-of-ai-differ-by-age; and "What We Learned About AI in 2026" (Dec 18, 2026). https://www.pewresearch.org/short-reads/2026/12/18/what-we-learned-about-ai-in-2026
14. Menlo Ventures, "2025: The State of Consumer AI". https://menlovc.com/wp-content/uploads/2025/11/menlo_ventures_consumer_ai_report-2025.pdf
15. Menlo Ventures, "2026: The State of Consumer AI" (Sep 16, 2026; Morning Consult, n=5,067, Jul 2026). https://menlovc.com/perspective/2026-the-state-of-consumer-ai/
16. Anthropic, "What 81,000 people want from AI" (Mar 2026). https://www.anthropic.com/features/81k-interviews
17. Anthropic Institute, "What half a million people want from AI" (Dec 10, 2026). https://institute.anthropic.com/your-thoughts-on-ai/analysis/
18. Epoch AI and Ipsos, near-daily AI use (Mar and Aug 2026). https://epoch.ai/data-insights/near-daily-ai-use-doubled
19. Ping Identity, 2026 Consumer Survey (Oct 6, 2026; Talker Research, 11,000). Press: https://press.pingidentity.com/2026-10-06-Ping-Identity-Survey-Finds-AI-Trust-Changes-When-Assistance-Turns-to-Action. Report page: https://www.pingidentity.com/en-us/docs/assets/4423-2026-consumer-survey-ai-trust
20. Okta, Harris Poll (10,000+ adults; Dec 8, 2026). https://www.okta.com/newsroom/articles/shoppers-want-ai-agents-to-hunt-for-holiday-deals-but-theyve-got-concerns
21. Adyen, Censuswide (11,000; Nov 3, 2026). https://www.adyen.com/press-and-media/adyen-research-young-shoppers-trust-ai-to-shop-on-behalf
22. Nuvei travel research (2026). https://www.nuvei.com/posts/ai-travel-report-2026
23. Accenture, Consumer Pulse 2026 (25,590 consumers; Jan 7 to 22, 2026). https://www.accenture.com/content/dam/accenture/final/accenture-com/document-fy26/q4/Accenture-Consumer-Pulse-2026.pdf
24. Blackbox Research for Sumsub (n=1,050). https://www.blackbox.com.sg/perspectives/the-delegation-contract-how-consumers-structure-trust-in-ai-agents

Vendor product pages (BET):

25. OpenAI Help, Dots privacy, security and safety FAQs. https://help.openai.com/en/articles/20001529-dots-privacy-security-and-safety-faqs ; Getting started with your dot. https://help.openai.com/en/articles/20001530-getting-started-with-your-dot
26. Google, Gemini Live agent post. https://blog.google/innovation-and-ai/products/gemini-app/new-gemini-live-agent
27. Anthropic, "Running auto mode in production" (Aug 7, 2026). https://claude.com/blog/auto-mode-in-production

## Not checked

- **OpenAI Signals, Sep 2026 topic and work shares.** The page text has charts only; the numbers were not in what I could read. The download page (https://openai.com/signals/data-download/) was not opened.
- **a16z retention.** Only the 7th edition text was read. The retention and "legacy apps return" charts and the 6th edition retention notes were not.
- **Microsoft Copilot shares.** The report publishes ranks, not shares, in the text I read. The PDF figures were not checked.
- **Anthropic January 2026 report.** The page did not load. Sep 2025 report (automation 39%, coding share) and its consumer split were not re-read.
- **Epoch explorer metrics** for tool use and reasoning-model use: named in the post, numbers not read.
- **Anthropic 490K study.** Only the headline findings were read. Percentages for what people want left untouched were not.
- **Consumer numbers for delete, memory and scheduled tasks.** Searched and not found (see table 3 and table 5).
- **Kinds of trust in other markets.** Blackbox is China, Hong Kong and Taiwan only; Adyen and Okta mix countries without a US split in the text I read.
- **Seen only as search snippets, not opened:** Lorikeet (Oct 2026, 1,966 US consumers), FIS Consumer Pulse, GoCardless, Riskified (Q1 2026), Worldpay, Talkdesk, Ecommpay, Brox Insights, and "Kenji" (7,675 US adults). Their numbers are not used.
- **Whether surveys on payment trust are inflated or deflated** by who paid for them. All "trust to act" sources here are commissioned by identity or payment firms except Menlo and Accenture, and I did not compare their sampling.
- **Nuvei's sample size and field dates** were not on the page text.
- **Gemini Agent and Gemini scheduled actions:** help pages exist, with no usage numbers.
- **Apple, Perplexity, Meta, xAI** usage disclosures: not searched beyond the a16z lines above.
