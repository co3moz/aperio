# Listing in the Microsoft Store

What to enter in Partner Center, for the first submission and to change later.
Fields that are not here stay empty.

## Submission

| Page | Field | Value |
| --- | --- | --- |
| Pricing and availability | Price | Free |
| | Markets | All |
| Properties | Category | Utilities & tools |
| | Privacy policy | Yes, `https://github.com/co3moz/aperio/blob/master/docs/privacy.md` |
| | Website | `https://github.com/co3moz/aperio` |
| | Support contact | `https://github.com/co3moz/aperio/issues` |
| | Display mode, system requirements | Nothing: it needs no special hardware |
| | Product declarations | Only "alternate drives or removable storage". Not the backup to OneDrive, and not accessibility, which nobody has tested |
| Age ratings | Questionnaire | See below |
| Packages | File | `Aperio_<version>_x64.msix`, from the artifact `microsoft-store-package` of the Release run |
| Submission options | Restricted capability `runFullTrust` | See below |
| | Notes for certification | See below |

### Pictures

Four screenshots a language, 3840 x 2160. Store logos: a poster of 1440 x 2160
with the name on it, which Windows shows first, and a square of 2160 x 2160 that
is filled to its corners. The app tile icons are the app's own, with its round
corners.

### Age ratings

The type is "All Other App Types".

| Question | Answer |
| --- | --- |
| Ratings-relevant content in the package | No |
| Users interact or exchange content with other users | No: visitors use their browser, and nobody meets, writes to or browses anybody in the app. The web and FTP servers of the Store answer the same. "Yes" is for apps such as Dropbox or Slack |
| Content that is not part of the download | No: it has no catalogue of anything |
| Promotes or sells what is age-restricted | No |
| Shares the user's location | No |
| Purchases of digital goods | No |
| Cash rewards, gift cards, cryptocurrency | No |
| Web browser or search engine | No |
| News or educational product | No |
| Ratings from a board, or physical media | No |

### Why it needs `runFullTrust`

> Aperio is a desktop program (Win32) made with Tauri. It starts a program of its own that is in the package, aperio-client.exe, which keeps the connection to the user's server and serves the folders and local programs the user chooses to share. It listens on local ports for connections the user wants to use, and lists the programs that wait for connections, so that the user can pick one. It does not need administrator rights and installs no driver and no service.

### Notes for certification

> Aperio needs an Aperio server, which users or their organization run themselves. A server for testing:
>
> Server address: `<address of the test server>`
> Token: `<token of the test server>`
>
> 1. Start the app, enter the address and the token, press Connect.
> 2. Press "A folder" and choose any folder with an index.html. Choose "Everyone" and press Share. The card shows the public address; the button beside it opens it in the browser.
> 3. Switch the card off: the address stops answering.
> 4. Closing the window leaves the app running beside the clock, on purpose, so that what is shared stays up. Quit is in the menu of that icon.
>
> Starting with Windows is off until the user switches it on in the preferences.

## English

**Short description:** Share a website, a folder, a database or a game server from this computer, through an Aperio server of your own.

**Description:**

Aperio needs an Aperio server: your own, or one somebody gives you access to. The server is free and open source, and runs on any small machine with a public address.

Signed in to it, this app makes something on your computer reachable from outside, without opening a port on your router. Pick a program that is running, such as the website you are building, or a folder, and get a public address for it. Decide who may visit: people with an account on your server, anybody with a password, or everyone.

It works the other way too: use a database, a remote desktop or a game server of another computer as if it were on yours.

Close the window and it keeps working beside the clock.

**Features:**

- Share a running program or a folder at a public address
- Share a connection such as a database, a remote desktop or a game server
- Use what other computers share, as if it were on this one
- Ask visitors for an account or a password
- Several servers at once
- See the last requests, and be told when something stops working
- Take over an existing aperio.yaml, with its cache, limits and headers
- No account with us, no advertising, no analytics

**Search terms:** tunnel, reverse proxy, localhost, self-hosted, port forwarding, share folder, webhook

**Under the screenshots:**

1. Everything you share on one screen, with its public address and its last requests
2. You decide who may visit, and what the server keeps for you
3. A public port for your game server, for friends without Aperio
4. Light or dark, as your system is set, and in eight languages

## Türkçe

**Kısa açıklama:** Bu bilgisayardaki bir siteyi, klasörü, veritabanını veya oyun sunucusunu kendi Aperio sunucun üzerinden paylaş.

**Açıklama:**

Aperio için bir Aperio sunucusu gerekir: kendi sunucun veya birinin sana erişim verdiği bir sunucu. Sunucu ücretsiz ve açık kaynaktır, herkese açık adresi olan küçük bir makinede çalışır.

Giriş yaptıktan sonra bu uygulama, bilgisayarındaki bir şeyi dışarıdan ulaşılabilir yapar; modeminde port açman gerekmez. Çalışan bir programı, örneğin geliştirdiğin siteyi veya bir klasörü seç, herkese açık bir adresi olsun. Kimlerin gireceğine sen karar ver: sunucunda hesabı olanlar, parolayı bilenler veya herkes.

Tersi de olur: başka bir bilgisayardaki veritabanını, uzak masaüstünü veya oyun sunucusunu kendi bilgisayarındaymış gibi kullan.

Pencereyi kapatınca da saatin yanında çalışmaya devam eder.

**Özellikler:**

- Çalışan bir programı veya klasörü herkese açık bir adresle paylaş
- Veritabanı, uzak masaüstü veya oyun sunucusu gibi bir bağlantıyı paylaş
- Başka bilgisayarların paylaştıklarını bu bilgisayardaymış gibi kullan
- Ziyaretçilerden hesap veya parola iste
- Aynı anda birden çok sunucu
- Son istekleri gör, bir şey çalışmayınca haberin olsun
- Var olan aperio.yaml dosyanı önbellek, sınır ve başlık ayarlarıyla içe aktar
- Bizde hesap yok, reklam yok, izleme yok

**Arama terimleri:** tünel, reverse proxy, localhost, kendi sunucum, port açma, klasör paylaşma, webhook

**Ekran görüntülerinin altına:**

1. Paylaştığın her şey tek ekranda, herkese açık adresi ve son istekleriyle
2. Kimlerin gireceğine ve sunucunun neyi saklayacağına sen karar verirsin
3. Oyun sunucun için herkese açık port, Aperio'su olmayan arkadaşların da katılsın
4. Sistemine göre açık veya koyu, sekiz dilde
