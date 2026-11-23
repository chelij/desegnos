# Desegnos customer evidence

Research date: 2026-11-08. This is hypothesis-generating desk research, not buyer validation.

## What was collected

The accompanying [ledger](customer-evidence-ledger.csv) contains **100 distinct public forum contributions from 10 Reddit threads**: 46 about Canva, 35 Lovable, 10 Webflow, and 9 Framer. A contribution is an original post or a meaningful comment. Replies by the same author count separately only when they make a different substantive point. These are **not 100 unique people, verified paying customers, or formal product reviews**. Promotional-looking comments and general advice can still be present; account identity and customer status were not verified. Short agreement-only replies, unrelated banter, duplicated text, vendor replies and automated comments were excluded from the counted ledger.

The ledger preserves thread links and author/reply locators. Individual comment permalinks were not resolved for every row. The June/July Lovable thread exposes dates but not usernames in the fetched text; its eight entries use chronological reply locators. Relative ages elsewhere are copied as displayed by the fetched page, which can be cached. They must not be converted into precise publication dates. Historical complaints establish experienced problems, not present product limitations.

This deliberately selected complaint sample cannot estimate complaint prevalence, churn, market size or willingness to pay. Ten threads are ten conversational clusters, not 100 independent observations. It covers only four products and has no formal G2/Capterra/Trustpilot review sample. Additional current counterevidence and a BYOK issue below are **outside the 100-count ledger**.

## Findings and implications

**The strongest opening is predictable revision.** In a Canva thread, a nonprofit orchestra marketer describes a background request changing unrelated branding; other contributors report unwanted changes to fonts, texture or background subjects. This suggests a demo worth testing: change one selected region while the rest visibly stays fixed. It does not prove people want another AI design tool. [C1: original discussion](https://www.reddit.com/r/canva/comments/1wzfwju/dear_canva_you_had_one_job_and_you_did_it_better/).

**An unwanted AI step can be worse than a missing AI feature.** Lovable contributors object to routing tiny edits through generation, paying for corrections, and needing a coding workflow to make simple changes. Some users say free inline text editing remains available; another reports attempting that mode and still encountering generation. Treat this as a control/discoverability problem with conflicting accounts, not proof every text edit is charged. [L1: visual edits discussion](https://www.reddit.com/r/lovable/comments/1uisn68/visual_edits_ugh/), [L2: minor edits discussion](https://www.reddit.com/r/lovable/comments/1vqte1a/making_minor_edits_complete_disaster_wasting/).

**Cost pain includes fear of experimentation.** Several Lovable users describe failed changes and repair loops consuming their allowance; others still value the debugging and expanded capabilities. Desegnos can test whether direct editing plus clear generation costs makes users more willing to revise. “BYOK is cheaper” is not established: provider spend and setup time still count. [L3: credit consumption discussion](https://www.reddit.com/r/lovable/comments/1v6xy1x/has_anyone_else_noticed_ai_credits_being_used/).

**Export helps experienced builders, but does not eliminate handoff work.** Historical Framer users liked the editor while objecting to restrictions and pricing; a designer explicitly says switching to code is not an option. A Webflow hosting dispute illustrates agency exposure to unexpected client costs, while other commenters challenge the traffic interpretation and describe grace periods or workarounds. Current pricing and capabilities require vendor verification. [F1: Framer departure discussion](https://www.reddit.com/r/framer/comments/1d9vvvh/why_i_left_framer_and_went_back_to_custome_code/), [W1: Webflow billing dispute](https://www.reddit.com/r/webflow/comments/1g5ema1/client_charged_nearly_700_for_the_month_thanks_to/).

**Feature bloat and moved controls are relevant; “all Canva users hate AI” is false.** Users report extra clicks, slower mobile work, and confusion after UI changes. Others remain satisfied, value templates, or describe successful template-guided AI workflows. Some supposedly removed tools were buried or later restored. Desegnos should keep ordinary selection, movement and text changes obvious, and test its entire workflow before treating a competitor's complaints as a reason to switch. [C2: control discussion](https://www.reddit.com/r/canva/comments/1wa1yuu/is_canva_just_absolute_trash_now/), [C3: AI workflow discussion](https://www.reddit.com/r/canva/comments/1vr5zup/ai_making_canva_hard_to_use/), [C4: changing UI discussion](https://www.reddit.com/r/canva/comments/1se7ze8/i_cant_with_canva_anymore/).

## Strongest disconfirming evidence

A September 2026 agency discussion reports growing demand for Webflow among larger marketing teams despite the agency offering a cheaper, faster AI-driven stack. Respondents value a familiar integrated editor, CMS, hosting and clear account handoff. This directly challenges a broad “everyone wants portable files” pitch. Ownership can mean freedom from maintaining infrastructure, not just possession of source files. Desegnos should start with people who already accept responsibility for delivery and hosting, rather than enterprise marketing teams expecting a managed system. These are practitioner reports, not audited sales figures. [Original Webflow demand discussion](https://www.reddit.com/r/webflow/comments/1wc2sda/everyone_on_reddit_seems_to_be_leaving_webflow/).

A non-coder in the Lovable repair thread reports that moving to an external coding tool was more difficult than tolerating credit costs. Lower AI spend alone cannot justify a workflow that is harder to understand. [L4: repair loops and migration discussion](https://www.reddit.com/r/lovable/comments/1nanyyr/i_have_lost_so_many_credits/).

## BYOK: narrow evidence, useful test

One Open Design user reported a successful Anthropic API connection that produced text without applying design-file edits. A maintainer confirmed a capability mismatch in that execution path. The issue closed after a warning shipped in May 2026; this does not establish the product's current capabilities. It does illustrate why “key connected” is insufficient onboarding evidence. A Desegnos first-run check should prove that a real request produces an editable object, including clear recovery when the chosen model lacks the needed capability. [Open Design issue #1106 and resolution](https://github.com/nexu-io/open-design/issues/1106).

No sizeable sample of nontechnical designers discussing API-key setup was obtained. BYOK willingness remains a material unknown; test it directly rather than claiming this evidence validates it.

## Buyer hypotheses to test

1. Freelance visual designers who already deliver simple static websites may pay attention to a selected-region edit that leaves approved work intact. Recruit on a recent revision incident, not general enthusiasm for AI.
2. The compelling deliverable may be a client-approved, responsive two-page export that survives reopening. “Infinite canvas” describes the mechanism, not the reason to switch.
3. Hobbyists can demonstrate activation but may provide weak evidence for a later hosted-generation business. Record professional status, actual task frequency, and recent spending separately.
4. Image/deck creators may prefer template abundance and collaboration to portability. Require observed repeat use before widening the initial website segment.

For interviews, ask for the last failed edit, what changed unintentionally, the actual workaround, time lost, who approved the work, and who owns future updates. Then observe the person completing that same revision in Desegnos, exporting it, checking phone/desktop appearance, and reopening the project. Test API-key setup separately. Positive opinions do not count as successful switching.

## Access and completeness

Direct public Reddit pages generally opened through web retrieval; one Framer code-export complaint thread returned a cache miss and was excluded. Search surfaced third-party complaint aggregators and affiliate comparison pages; their claimed counts were not used. No login walls were bypassed, private groups accessed, or people contacted. The sample satisfies a 100-contribution exploration target but **does not satisfy the post's stricter 100+ formal customer-review corpus**. There is no defensible claim to have found every relevant forum thread.
