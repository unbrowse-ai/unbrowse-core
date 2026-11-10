# The 59-case search bank, learned once and replayed browserlessly

The bank's `search-cases.json` run by hand against a scratch node (127.0.0.1:7796, `~/.unbrowse` of its own), on
2026-11-10. Each case was asked twice: first with the case's first value (the node walks the page in its browser and
keeps a route), then with a second value. The second ask is the test: `how: called` and `browser: false` mean the
route answered over plain HTTP, with no browser.

**33 of the 59 cases answered browserlessly.** The second ask is listed with its milliseconds and whether the second
value is in the answer (the value is searched in the whole reply, so a site that echoes it back counts).

| Site | 1st ask | 2nd ask | ms | browser | 2nd value in answer |
|---|---|---|---|---|---|
| pypi.org | learned | called | 567 | false | yes |
| carousell.sg | learned (page route, picked) | called | 2406 | false | yes |
| postgresql.org | learned | called | 702 | false | yes |
| kubernetes.io | learned | called | 336 | false | yes |
| archive.org | learned | called | 1061 | false | yes |
| britannica.com | learned | called | 384 | false | yes |
| nasa.gov | learned | called | 2424 | false | yes |
| itch.io | learned | called | 237 | false | yes |
| mayoclinic.org | learned | called | 665 | false | yes |
| mastodon.social | learned | called | 601 | false | yes |
| asos.com | learned | called | 522 | false | no |
| mi.com | learned | called | 754 | false | yes |
| vanguard.com | learned | called | 101 | false | yes |
| marriott.com | learned | called | 1242 | false | no |
| accuweather.com | learned | called | 535 | false | yes |
| allrecipes.com | learned | called | 873 | false | yes |
| substack.com | learned | called | 1582 | false | yes |
| wordpress.com | learned | called | 447 | false | yes |
| pexels.com | learned | called | 2499 | false | yes |
| wp.pl | learned | called | 586 | false | no |
| usatoday.com | learned | called | 3151 | false | yes |
| canva.com | learned | called | 591 | false | yes |
| roblox.com | learned | called | 247 | false | yes |
| minecraft.net | learned | called | 684 | false | yes |
| discord.com | learned | called | 878 | false | yes |
| booking.com | learned | called | 1411 | false | no |
| airbnb.com | learned | called | 1271 | false | yes |
| amazon.com | learned | called | 1177 | false | yes |
| google.co.jp | learned | called | 905 | false | no |
| target.com | learned | called | 2210 | false | yes |
| amazon.co.jp | learned | called | 1471 | false | no |
| makemytrip.com | learned | called | 241 | false | no |
| google.com | learned | called | 471 | false | yes |

## The rest, and what stopped each

| Sites | Outcome | Why |
|---|---|---|
| ebay.de, ieee.org, loc.gov, hilton.com, dailymotion.com, opentable.sg, ebay.com, sogou.com | `how: browse` | the search needs clicks in the page; no route to replay |
| vivo.com.cn, chase.com, lazada.com, hbo.com | 502 | the node's walk failed against the site |
| sberbank.ru, service.gov.uk | 422 | the site refused the walk |
| youku.com | gate | the search answers "请验证后继续" with a QR to complete in the Youku app |
| reddit.com | gate | "You've been blocked by network security" |
| bestbuy.com | gate | a country chooser |
| pinterest.com | login wall | "Welcome to Pinterest — log in" |
| aljazeera.com, foodnetwork.com, huawei.com, mysql.com | learned twice | the second ask relearned the page in the browser |
| etsy.com, trip.com | learned, called | `browser: true` on the second ask: the route needed the page again |
| bild.de | not run | the case URL carries no query placeholder |
| www.google.com | not run | the flights case is a JS interface; `google.com` (map) passed instead |

## What the bank's gates actually were

Probed with the node's challenge primitive before the run: `youku.com` answers a QR/app verification page
(`为确认您是真人，请按照页面提示完成验证`), `reddit.com` a network-security block, `bestbuy.com` a country chooser,
`pinterest.com` a login wall. None of these is a puzzle: there is nothing to look at and answer.

`sogou.com` is the one solvable gate met in the bank: after repeated searches its results page becomes a click-in-order
captcha (`请依次点击【任,应,姜,汤】`, a character image and 提交). The agent read the characters from the screenshot,
clicked them in the requested order, and the page answered `验证成功` (verification successful); the next search in
that browser returned results. Sogou re-gates a new tab, so the clearance did not become a route: its learner answers
`how: browse` for the search page, and the run records it there.

The captcha types the stack does meet (reCAPTCHA v2, hCaptcha, Turnstile, a text challenge) were passed separately and
server-verified on the providers' own demo pages, not in this bank.

`asks` was true on `google.co.jp`, `pinterest.com` and `nowsecure.nl` for widgets that are not challenges (a Google
sign-in frame, a Pinterest sign-in frame, and a page that draws a picture of a Turnstile): the detector errs toward
"look", and the agent's look settles it. After this run the page's own words count too (`captcha`, `验证码`, "verify
you are human", "slide to verify", "human verification"), which is what makes the Sogou page read `asks: true`.
