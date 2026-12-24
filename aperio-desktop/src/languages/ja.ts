export const ja: Record<string, string> = {
  // Connecting
  'Connect to your server': 'サーバーに接続',
  'Share what runs on this computer, and use what others share.':
    'このコンピューターで動いているものを共有したり、ほかの人が共有しているものを使ったりできます。',
  'Server address': 'サーバーのアドレス',
  Token: 'Token',
  'Whoever runs the server gives you both.': 'どちらもサーバーの管理者から受け取ります。',
  Connect: '接続',
  'Connecting…': '接続しています…',
  // Home
  'Share something from this computer': 'このコンピューターのものを共有',
  'Shared from here': 'ここから共有中',
  'A program': 'プログラム',
  'Something running on this computer, such as a website you are building':
    'このコンピューターで動いているもの。制作中のサイトなど',
  'A folder': 'フォルダー',
  'Its files, as a website': '中のファイルをサイトとして公開',
  'Use something from another computer': 'ほかのコンピューターのものを使う',
  'Used from elsewhere': 'ほかから使用中',
  'A shared connection': '共有されている接続',
  'Such as a database, a remote desktop or a game server':
    'データベース、リモートデスクトップ、ゲームサーバーなど',
  'This keeps working when you close the window.': 'ウィンドウを閉じても動き続けます。',
  Cancel: 'キャンセル',
  'A connection': '接続',
  'For other computers: a database, a remote desktop or a game server':
    'ほかのコンピューター向け：データベース、リモートデスクトップ、ゲームサーバー',
  'You have an aperio.yaml? Take it over': 'aperio.yaml をお持ちですか？取り込む',
  'Added {count}, switched off. Stop the client that ran them before you switch them on.':
    '{count}件をオフの状態で追加しました。オンにする前に、これまで動かしていたクライアントを停止してください。',
  'Nothing in it was new.': '新しいものはありませんでした。',
  'Not taken over: {keys}': '取り込まなかったもの：{keys}',
  'Aperio {version} is out, and fits your server.':
    'Aperio {version} が公開されました。お使いのサーバーに対応しています。',
  Download: 'ダウンロード',
  // Preferences
  Language: '言語',
  'As the computer ({language})': 'コンピューターと同じ（{language}）',
  Preferences: '設定',
  'Start with the computer': 'コンピューターと一緒に起動',
  'Without the window. What is on is shared from then on':
    'ウィンドウは開きません。オンのものはその時点から共有されます',
  Log: 'ログ',
  'What happened, for whoever helps you when something does not work. It has addresses in it, and no passwords':
    '起きたことの記録です。うまく動かないときに、助けてくれる人に渡せます。アドレスは含まれますが、パスワードは含まれません',
  'Nothing yet': 'まだ何もありません',
  Show: '表示',
  Copy: 'コピー',
  'Show the file': 'ファイルを表示',
  'Aperio {version}': 'Aperio {version}',
  // A service
  'Share {title}': '{title}を共有',
  'Not shared': '共有していません',
  'Getting an address…': 'アドレスを取得しています…',
  'Copy address': 'アドレスをコピー',
  Copied: 'コピーしました',
  'Open in browser': 'ブラウザーで開く',
  'Open to everyone': '誰でもアクセス可能',
  'Asks for a password': 'パスワードが必要',
  'For Aperio accounts': 'Aperio アカウント向け',
  Edit: '編集',
  Delete: '削除',
  'Delete {title}? Its address may go to someone else.':
    '{title}を削除しますか？アドレスはほかの人に割り当てられることがあります。',
  'Nothing is running there, so visitors get an error. Start your program.':
    'そこでは何も動いていないため、訪問者にはエラーが表示されます。プログラムを起動してください。',
  'As imported': '取り込んだまま',
  'What aperio.yaml or the server says about it': 'aperio.yaml またはサーバーの指定に従います',
  // The other settings of a service
  'More settings': 'その他の設定',
  'As in aperio.yaml': 'aperio.yaml と同じ書き方',
  'What is under the name of the service there, without target, hostname and access':
    'ファイル内でサービス名の下に書く内容です。target、hostname、access は除きます',
  Cache: 'キャッシュ',
  'The server keeps answers and gives them to the next visitor without asking here':
    'サーバーがレスポンスを保存し、次の訪問者にはここに問い合わせずに返します',
  'Keep answers': 'レスポンスを保存する',
  'Give them out while this computer is off': 'このコンピューターの電源が切れていても返す',
  'Ask whether an old one has changed before fetching it again':
    '古いものは、取得し直す前に変更の有無を確認する',
  'Where they are kept': '保存先',
  'A rule for some paths': '一部の path 用のルール',
  Paths: 'Path',
  'While this computer is off': 'このコンピューターの電源が切れているとき',
  'What follows the "?"': '「?」の後ろの部分',
  'How long': '保存期間',
  'As the program says': 'プログラムの指定どおり',
  'Also for visitors with cookies': 'cookie を持つ訪問者にも使う',
  'And in YAML: {keys}': 'YAML にはほかに：{keys}',
  'In memory': 'メモリ',
  'On disk': 'ディスク',
  'Large ones on disk': '大きいものはディスク',
  'As above': '上と同じ',
  'Counts, without trackers': '区別する（トラッキング用を除く）',
  Counts: '区別する',
  'Does not count': '区別しない',
  Yes: 'はい',
  No: 'いいえ',
  Limits: '制限',
  'An empty one is no limit of its own': '空欄の場合、個別の制限はありません',
  'Requests at once': '同時リクエスト数',
  'Open WebSockets': '開いている WebSocket の数',
  'Largest answer': 'レスポンスの最大サイズ',
  'Largest upload': 'アップロードの最大サイズ',
  'Time to answer': '応答までの時間',
  Headers: 'Header',
  'A header': 'Header',
  'What to do with it': '処理の内容',
  Value: '値',
  'Set for the program': 'プログラム向けに追加',
  'Hide from the program': 'プログラムに見せない',
  'Set for the visitor': '訪問者向けに追加',
  'Hide from the visitor': '訪問者に見せない',
  'Everything else': 'その他すべて',
  'Edited as YAML': 'YAML で編集します',
  'Not set': '未設定',
  // What other computers may connect to
  'For computers on this server': 'このサーバーのコンピューター向け',
  'Delete {title}? The others cannot connect to it any more.':
    '{title}を削除しますか？ほかの人は接続できなくなります。',
  'Nothing is running there, so nobody can connect. Start your program.':
    'そこでは何も動いていないため、誰も接続できません。プログラムを起動してください。',
  'Connect to what?': '何に接続しますか？',
  'Its port, when you know it': 'ポート（わかる場合）',
  'The others see it under this name': 'ほかの人にはこの名前で表示されます',
  'Where it is': '場所',
  Kind: '種類',
  'Encrypt it so that the server cannot read it': 'サーバーが読み取れないように暗号化する',
  'Optional. The others need the same one': '任意。ほかの人も同じものが必要です',
  'Computers on this server can connect to it when their token allows it. In their Aperio it is under "A shared connection".':
    'このサーバーのコンピューターは、token で許可されていれば接続できます。相手の Aperio では「共有されている接続」に表示されます。',
  // A connection
  'Use {title}': '{title}を使う',
  'Not in use': '使っていません',
  Ready: '準備完了',
  'Delete {title}?': '{title}を削除しますか？',
  'Which connection?': 'どの接続ですか？',
  'in use': '使用中',
  offline: 'オフライン',
  'There is nothing to use. Either no computer is sharing a connection right now, or your token may not use them. Whoever runs the server can allow it.':
    '使えるものがありません。今は接続を共有しているコンピューターがないか、お使いの token では許可されていません。サーバーの管理者が許可できます。',
  'Port on this computer': 'このコンピューターのポート',
  'Your programs connect to it here. Leave it empty and a free one is chosen':
    'お使いのプログラムはここに接続します。空欄にすると、空いているポートが選ばれます',
  Secret: 'シークレット',
  'Only if whoever shares it gave you one': '共有している人から受け取った場合のみ',
  Use: '使う',
  // Adding
  Back: '戻る',
  'Which program?': 'どのプログラムですか？',
  'Nothing that can be shared is running. Start your program, then look again.':
    '共有できるものが動いていません。プログラムを起動してから、もう一度探してください。',
  'Look again': 'もう一度探す',
  'port {port}': 'ポート {port}',
  'It is not in the list': '一覧にありません',
  'Port or address': 'ポートまたはアドレス',
  'An address is for another device here, such as http://192.168.1.20':
    'アドレスは、http://192.168.1.20 のようなネットワーク内の別の機器に使います',
  Continue: '続ける',
  Name: '名前',
  'Who can visit?': '誰がアクセスできますか？',
  'People with an Aperio account': 'Aperio アカウントを持つ人',
  'They sign in to your server first': '先にサーバーへサインインします',
  'Anyone with the password': 'パスワードを知っている人',
  'You choose a user name and a password': 'ユーザー名とパスワードを決めます',
  Everyone: '全員',
  'Whoever has the address, without signing in': 'アドレスを知っている人なら誰でも。サインイン不要',
  'User name': 'ユーザー名',
  Password: 'パスワード',
  'Every file in this folder can be opened, hidden ones too.':
    'このフォルダーのファイルは、隠しファイルも含めてすべて開けます。',
  Address: 'アドレス',
  'Leave it empty and the server gives you one': '空欄にすると、サーバーが割り当てます',
  Share: '共有',
  Save: '保存',
  'Change what is shared': '共有するものを変更',
  // Servers
  'Your servers': 'サーバー',
  'Another server': '別のサーバー',
  'Leave it empty to keep the one there is': '今のものを使い続ける場合は空欄にします',
  'Through a proxy': 'Proxy を経由する',
  'Address of the proxy': 'Proxy のアドレス',
  'Only for a network that has no other way out, as in some offices':
    '一部のオフィスのように、ほかに外へ出る方法がないネットワーク専用です',
  'Or make a token on the dashboard and press "Open in Aperio Desktop" there.':
    'または、ダッシュボードで token を作成し、「Aperio Desktop で開く」を押してください。',
  'You are signed in to this server already. Use the new token from now on?':
    'このサーバーにはすでにサインインしています。今後は新しい token を使いますか？',
  'Sign this computer in to this server? Only do it if you have just asked for it.':
    'このコンピューターでこのサーバーにサインインしますか？ご自身で今操作した場合にのみ進めてください。',
  Close: '閉じる',
  'Use the new token': '新しい token を使う',
  'Sign in': 'サインイン',
  'Sign out': 'サインアウト',
  'Signing out…': 'サインアウトしています…',
  'Sign out of {server}? Everything set up for it is deleted, and you need the token to come back.':
    '{server} からサインアウトしますか？このサーバー用の設定はすべて削除され、戻るには token が必要です。',
  // While something is being done
  'One moment…': '少しお待ちください…',
  'Your security software may be looking at Aperio first. It does that once.':
    'セキュリティソフトが先に Aperio を確認しているのかもしれません。確認は一度だけです。',
  'Checking your file…': 'ファイルを確認しています…',
  'Checking the settings…': '設定を確認しています…',
  'Opening a port on the server…': 'サーバーのポートを開いています…',
  // Notifications
  'Tell me when something stops working': '動かなくなったら知らせる',
  'As a notification, when this window is not in front':
    'このウィンドウが前面にないときに通知します',
  'The program behind it is not running any more.': '元のプログラムが動いていません。',
  'The connection to the server is lost. It is tried again and again.':
    'サーバーとの接続が切れました。再接続を繰り返しています。',
  'The computer that shares it is not connected any more.':
    '共有元のコンピューターの接続が切れました。',
  'It works again.': '再び動いています。',
  // Requests
  'Last requests': '最近のリクエスト',
  'Nobody has asked for anything yet. What the server answers from its cache is not listed.':
    'まだリクエストはありません。サーバーがキャッシュから返したものは表示されません。',
  // A folder
  'It is a single-page app': 'シングルページアプリ',
  'Every address in it opens index.html, as React, Vue and the like expect':
    'React や Vue などが前提とするとおり、どのアドレスでも index.html を開きます',
  'Page for what is not found': '見つからないときのページ',
  'A file of this folder. Without one the browser shows its own':
    'このフォルダーのファイルです。指定しないと、ブラウザーのページが表示されます',
  // A public port
  'Most programs use TCP, and some games UDP':
    'ほとんどのプログラムは TCP、一部のゲームは UDP を使います',
  'Open to people without Aperio': 'Aperio がない人にも公開',
  'A port of the server leads here, for a game your friends join':
    'サーバーのポートがここにつながります。友だちが参加するゲームなどに',
  'Port on the server': 'サーバーのポート',
  Any: 'おまかせ',
  'Address people use': '接続に使うアドレス',
  'The server’s': 'サーバーのアドレス',
  'The port has to be open in the firewall of the server too. If the server is behind Cloudflare or another CDN, enter its real address: they pass on websites only.':
    'サーバーのファイアウォールでもポートを開ける必要があります。サーバーが Cloudflare などの CDN の後ろにある場合は、実際のアドレスを入力してください。CDN が通すのはサイトだけです。',
  'Anybody who finds the port can connect. Only share what asks for a password itself, or does no harm.':
    'ポートを見つけた人は誰でも接続できます。それ自体がパスワードを求めるものか、害のないものだけを共有してください。',
  Forms: 'フォーム',
  // The icon beside the clock
  'Open Aperio': 'Aperio を開く',
  Quit: '終了',
  // Reasons
  'The server does not accept this token. It may be mistyped, expired or revoked.':
    'サーバーがこの token を受け付けません。入力ミス、期限切れ、または取り消された可能性があります。',
  'The server has no room for another connection right now.':
    '今はサーバーに新しい接続の空きがありません。',
  'This app and the server are from different releases. One of them has to be updated.':
    'このアプリとサーバーのバージョンが合っていません。どちらかを更新する必要があります。',
  'The server is missing a feature this needs.': '必要な機能がサーバーにありません。',
  'This token may not decide who gets in. Ask whoever runs the server for one that may.':
    'この token では、誰がアクセスできるかを決められません。決められるものをサーバーの管理者に依頼してください。',
  'The server refused the connection.': 'サーバーが接続を拒否しました。',
  'The server cannot be reached. Check its address and your internet connection.':
    'サーバーに接続できません。アドレスとインターネット接続を確認してください。',
  'Nobody is sharing this right now, or your token may not use it.':
    '今は誰も共有していないか、お使いの token では使えません。',
  'The computer sharing this is not connected right now.':
    '共有元のコンピューターは今接続していません。',
  'Another program on this computer is using this port. Choose another one.':
    'このコンピューターの別のプログラムがこのポートを使っています。別のポートを選んでください。',
  'This token may not open public ports. Whoever runs the server can allow it.':
    'この token では公開ポートを開けません。サーバーの管理者が許可できます。',
  'The server does not see this connection yet. Try again in a moment.':
    'サーバーがまだこの接続を認識していません。少し待ってからもう一度お試しください。',
  'An encrypted connection cannot be open to everyone.': '暗号化された接続は全員に公開できません。',
  'The server has no public ports set aside for you. Whoever runs it can do that.':
    'サーバーに、あなた用の公開ポートが用意されていません。サーバーの管理者が用意できます。',
  'This port is not one of those set aside for you. Leave it empty to get one that is.':
    'このポートは、あなた用に用意されたものではありません。空欄にすると、使えるポートが割り当てられます。',
  'Something else on the server is using this port. Choose another one.':
    'サーバーの別のものがこのポートを使っています。別のポートを選んでください。',
  'All of the public ports set aside for you are in use.':
    'あなた用の公開ポートはすべて使用中です。',
  'Enter the port that should be open on the server.': 'サーバーで開くポートを入力してください。',
  'The server could not open the port.': 'サーバーがポートを開けませんでした。',
  'This server is too old to open public ports. It has to be updated.':
    'このサーバーは古いため、公開ポートを開けません。更新が必要です。',
  'These settings cannot be used.': 'この設定は使えません。',
  'That is not an address. It looks like http://192.168.1.20:8080.':
    'アドレスではありません。http://192.168.1.20:8080 のように入力します。',
  'This is shared already.': 'すでに共有しています。',
  'These have fields of their own above. Take them out of the settings.':
    'これらには上に専用の欄があります。設定から取り除いてください。',
  'This file cannot be read.': 'このファイルを読み取れません。',
  'Aperio stopped unexpectedly and is starting again.':
    'Aperio が予期せず停止したため、再起動しています。',
  'This app could not start a part of itself. Security software may be holding it back.':
    'アプリの一部を起動できませんでした。セキュリティソフトが止めている可能性があります。',
  'Enter the address of your server.': 'サーバーのアドレスを入力してください。',
  'That is not an address. It looks like aperio.example.com.':
    'アドレスではありません。aperio.example.com のように入力します。',
  'Enter your token.': 'Token を入力してください。',
  'Give it a name.': '名前を付けてください。',
  'Choose a program, or enter its port.': 'プログラムを選ぶか、ポートを入力してください。',
  'There is no such page in this folder.': 'このフォルダーにそのページはありません。',
  'This link does not work. Make a new token on the dashboard and try again.':
    'このリンクは使えません。ダッシュボードで新しい token を作成して、もう一度お試しください。',
  'This was switched off in the settings of Windows. Switch it on there, under Apps, Startup.':
    'これは Windows の設定でオフになっています。「アプリ」の「スタートアップ」でオンにしてください。',
  'That folder does not exist any more.': 'そのフォルダーはもうありません。',
  'Enter a user name and a password.': 'ユーザー名とパスワードを入力してください。',
  'A user name cannot contain ":", and neither one can contain "${".':
    'ユーザー名に「:」は使えません。ユーザー名にもパスワードにも「${」は使えません。',
  'A port is a number up to 65535.': 'ポートは 65535 以下の数字です。',
  'Choose what to use.': '使うものを選んでください。',
  'A secret cannot contain "${".': 'シークレットに「${」は使えません。',
  'That is not an address. It looks like photos.example.com.':
    'アドレスではありません。photos.example.com のように入力します。',
}
