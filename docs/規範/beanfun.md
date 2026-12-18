# beanfun — beanfun 網站協定

歸屬見 [模組歸屬總表](../規範.md) 的 `beanfun` 條。

（2026-09-14 首次建檔，隨 [#8](https://github.com/xense999/KZ-Login/issues/8) 帳密登入；以下只記登入相關契約，其餘介面待動到時補。）

## 公開介面（登入）

- `open_login_page(client, skey) -> LoginPage`：載入登入頁並呼叫 `InitLogin`；`LoginPage` 對外有 `skey`（收尾 `complete_login` 要用）、`verification_token`、`captcha_site_key`、`url()`。
- QR：`init_qr_login` → `poll_qr` → `finalize_qr`。
- 帳密：`check_account_type(client, page, account, captcha)`、`account_login(client, page, account, password, captcha)`，都回傳 `LoginStep`（`Proceed`／`CaptchaRequired`／`Rejected(msg)`／`UseQr(msg)`）。
- `complete_login(client, cookie_store, skey) -> bfWebToken`：兩種登入共用的收尾。
- `login_index_url(skey)`：這把 key 的登入頁網址（`gamapass` 的視窗從這裡出發）。

## 公開介面（網域，2026-12-16）

- `SITE_DOMAIN`：beanfun 所有 host 共同的網域（`games.gamania.com`）。
- `LOGIN_HOST`：登入頁的 host（`gamapass` 的腳本、`captcha` 的覆蓋層只在這上面動作）。
- `PORTAL_BASE`：入口（帳號瀏覽器的首頁）。
- `SESSION_COOKIE_URLS`：登入態散在的網址（入口、登入頁、SSO 檢查點）；`browser` 與 `gamapass` 清舊的、撈新的都問這幾個。
- `is_site_host(host)`：這個 host／cookie 網域是不是 beanfun 自己的（`SITE_DOMAIN` 本身或底下的）。`gamania.com` 其他地方（例如 GamaPass 的 `accounts.gamania.com`）不算。
- `WEB_TOKEN_COOKIE`：登入 token 的 cookie 名稱（`bfWebToken`）。**新登入發的 token 掛在 `.gamania.com`**（2026-12-18 實測），不在 `is_site_host` 的範圍內；要找 token 一律看名字，不看網域。
- `LEGACY_SITE_DOMAIN`、`is_legacy_host(host)`：搬家前的網域（`beanfun.com`）。活動站還沒搬，它的 SSO 要在這個網域上讀到 token（2026-12-18，見總表 `browser` 條）。登入、OTP、啟動遊戲不碰它。
- `BROWSER_COOKIE_URLS`：`SESSION_COOKIE_URLS` 再加上舊的 SSO 檢查點，是帳號瀏覽器注入前要掃的網址。

## 單一來源

- **登入回應怎麼判讀**只寫在 `read_account_type`／`read_account_login`（純函式，有單元測試，測資含 2026-09-14 實測回應）。
- **登入成功後的收尾**（SendLogin → return.aspx → 讀 bfWebToken）只寫在 `complete_login`；QR 與帳密都呼叫它。
- **beanfun 的網域**只寫在本模組開頭的 `site!()` 一處；每個 host、base、origin 都由它組出來，其他模組（`browser`、`gamapass`、`captcha`）一律引用上面的網域介面，不自己寫 host 字串。下次搬家只改那一行。

## 不變量

- 看不懂的回應（非 JSON、未知 ResultCode）一律回 `Err`，**絕不**判成「密碼錯」或「要驗證」。
- 要求驗證的判定：`ResultData.IsRecaptcha == true` **或**訊息含「機器人」（CheckAccountType 的回應沒有這個旗標，只有訊息）。
- 檢查帳號類型：`ResultCode` 不是 1 就一律當成拒絕（含要驗證）；送出帳密則只認 0／1／2，其他代碼視為錯誤（2026-09-14 審查後修正）。
- `UseQr` 的訊息＝我們自己的原因說明，beanfun 原文是人看得懂的中文時接在後面；`Success`、`AccountLock` 這類狀態字和進階驗證的導向網址都不顯示給使用者。

- **所有 beanfun host 必須是同一套，新舊不可混用**（2026-12-16 實機，beanfun 從 `beanfun.com` 搬到 `games.gamania.com`；入口 `tw.`、登入頁 `login.`、SSO 檢查點 `auth.`，最後這個取代 `tw.newlogin.beanfun.com`）。舊 host 目前還會回應，但：
  - key 是哪個入口發的，登完就送回哪個入口的 `return.aspx`；舊入口查不到新登入系統發的東西（`No such auth key and secret code`）。
  - GamaPass 回程固定落在新的登入 host；從舊登入頁出發的 session 在那裡對不上 nonce（`AUCB001`）。
  - 登入態的 cookie 發在哪個網域，之後的 OTP／啟動遊戲就得打那個網域，否則 cookie 不會被送出，判成未登入（`SESSION_EXPIRED`）。

## 禁止

- 在本模組外解析 beanfun 回應 JSON —— 正面做法：在本模組加判讀函式並補測試。
