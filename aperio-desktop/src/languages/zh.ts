export const zh: Record<string, string> = {
  // Connecting
  'Connect to your server': '连接到您的服务器',
  'Share what runs on this computer, and use what others share.':
    '分享这台计算机上运行的内容，也可以使用别人分享的内容。',
  'Server address': '服务器地址',
  Token: 'Token',
  'Whoever runs the server gives you both.': '这两项都由服务器管理员提供。',
  Connect: '连接',
  'Connecting…': '正在连接…',
  // Home
  'Share something from this computer': '从这台计算机分享内容',
  'Shared from here': '从这里分享的内容',
  'A program': '程序',
  'Something running on this computer, such as a website you are building':
    '在这台计算机上运行的内容，例如您正在开发的网站',
  'A folder': '文件夹',
  'Its files, as a website': '将其中的文件作为网站',
  'Use something from another computer': '使用另一台计算机上的内容',
  'Used from elsewhere': '正在使用的外部内容',
  'A shared connection': '别人分享的连接',
  'Such as a database, a remote desktop or a game server': '例如数据库、远程桌面或游戏服务器',
  'This keeps working when you close the window.': '关闭窗口后仍会继续运行。',
  Cancel: '取消',
  'A connection': '连接',
  'For other computers: a database, a remote desktop or a game server':
    '供其他计算机使用：数据库、远程桌面或游戏服务器',
  'You have an aperio.yaml? Take it over': '已有 aperio.yaml？导入它',
  'Added {count}, switched off. Stop the client that ran them before you switch them on.':
    '已添加 {count} 项，均为关闭状态。开启之前，请先停止原来运行它们的客户端。',
  'Nothing in it was new.': '其中没有新内容。',
  'Not taken over: {keys}': '未导入：{keys}',
  'Aperio {version} is out, and fits your server.': 'Aperio {version} 已发布，并且适合您的服务器。',
  Download: '下载',
  // Preferences
  Language: '语言',
  'As the computer ({language})': '跟随计算机（{language}）',
  Preferences: '设置',
  'Start with the computer': '随计算机启动',
  'Without the window. What is on is shared from then on':
    '不显示窗口。已开启的内容从那时起即被分享',
  Log: '日志',
  'What happened, for whoever helps you when something does not work. It has addresses in it, and no passwords':
    '发生过的事情，供出问题时帮助您的人查看。其中包含地址，但不包含密码',
  'Nothing yet': '暂无内容',
  Show: '显示',
  Copy: '复制',
  'Show the file': '显示文件',
  'Aperio {version}': 'Aperio {version}',
  // A service
  'Share {title}': '分享 {title}',
  'Not shared': '未分享',
  'Getting an address…': '正在获取地址…',
  'Copy address': '复制地址',
  Copied: '已复制',
  'Open in browser': '在浏览器中打开',
  'Open to everyone': '对所有人开放',
  'Asks for a password': '需要密码',
  'For Aperio accounts': '仅限 Aperio 账户',
  Edit: '编辑',
  Delete: '删除',
  'Delete {title}? Its address may go to someone else.': '删除 {title}？它的地址可能会分配给别人。',
  'Nothing is running there, so visitors get an error. Start your program.':
    '那里没有程序在运行，访客会看到错误。请启动您的程序。',
  'As imported': '保持导入时的设置',
  'What aperio.yaml or the server says about it': '以 aperio.yaml 或服务器的设置为准',
  // The other settings of a service
  'More settings': '更多设置',
  'As in aperio.yaml': '与 aperio.yaml 中相同',
  'What is under the name of the service there, without target, hostname and access':
    '即该文件中服务名称下的内容，不含 target、hostname 和 access',
  Cache: '缓存',
  'The server keeps answers and gives them to the next visitor without asking here':
    '服务器会保存响应并提供给下一位访客，无需再向这里请求',
  'Keep answers': '保存响应',
  'Give them out while this computer is off': '这台计算机关机时也提供',
  'Ask whether an old one has changed before fetching it again':
    '重新获取旧响应之前，先询问它是否有变化',
  'Where they are kept': '保存位置',
  'A rule for some paths': '针对部分 path 的规则',
  Paths: 'Path',
  'While this computer is off': '这台计算机关机时',
  'What follows the "?"': '“?”之后的内容',
  'How long': '保存多久',
  'As the program says': '由程序决定',
  'Also for visitors with cookies': '也用于带有 cookie 的访客',
  'And in YAML: {keys}': 'YAML 中还有：{keys}',
  'In memory': '内存中',
  'On disk': '磁盘上',
  'Large ones on disk': '较大的存磁盘',
  'As above': '与上面相同',
  'Counts, without trackers': '区分，忽略跟踪参数',
  Counts: '区分',
  'Does not count': '不区分',
  Yes: '是',
  No: '否',
  Limits: '限制',
  'An empty one is no limit of its own': '留空表示不单独设限',
  'Requests at once': '同时请求数',
  'Open WebSockets': '打开的 WebSocket 数',
  'Largest answer': '最大响应',
  'Largest upload': '最大上传',
  'Time to answer': '响应时间',
  Headers: 'Header',
  'A header': 'Header',
  'What to do with it': '如何处理',
  Value: '值',
  'Set for the program': '为程序添加',
  'Hide from the program': '对程序隐藏',
  'Set for the visitor': '为访客添加',
  'Hide from the visitor': '对访客隐藏',
  'Everything else': '其他所有设置',
  'Edited as YAML': '以 YAML 编辑',
  'Not set': '未设置',
  // What other computers may connect to
  'For computers on this server': '供此服务器上的计算机使用',
  'Delete {title}? The others cannot connect to it any more.':
    '删除 {title}？其他人将无法再连接到它。',
  'Nothing is running there, so nobody can connect. Start your program.':
    '那里没有程序在运行，因此无人可以连接。请启动您的程序。',
  'Connect to what?': '要连接到什么？',
  'Its port, when you know it': '端口（如果您知道）',
  'The others see it under this name': '其他人看到的名称',
  'Where it is': '所在位置',
  Kind: '类型',
  'Encrypt it so that the server cannot read it': '加密，使服务器无法读取',
  'Optional. The others need the same one': '可选。其他人需要使用相同的密钥',
  'Computers on this server can connect to it when their token allows it. In their Aperio it is under "A shared connection".':
    '此服务器上的计算机只要 token 允许，就可以连接到它。在他们的 Aperio 中，它位于“别人分享的连接”下。',
  // A connection
  'Use {title}': '使用 {title}',
  'Not in use': '未使用',
  Ready: '就绪',
  'Delete {title}?': '删除 {title}？',
  'Which connection?': '哪个连接？',
  'in use': '使用中',
  offline: '离线',
  'There is nothing to use. Either no computer is sharing a connection right now, or your token may not use them. Whoever runs the server can allow it.':
    '没有可用的内容。可能目前没有计算机在分享连接，也可能您的 token 无权使用。服务器管理员可以授予权限。',
  'Port on this computer': '这台计算机上的端口',
  'Your programs connect to it here. Leave it empty and a free one is chosen':
    '您的程序从这里连接。留空则自动选择一个空闲端口',
  Secret: '密钥',
  'Only if whoever shares it gave you one': '仅当分享者给了您密钥时填写',
  Use: '使用',
  // Adding
  Back: '返回',
  'Which program?': '哪个程序？',
  'Nothing that can be shared is running. Start your program, then look again.':
    '没有正在运行且可以分享的程序。请启动您的程序，然后重新查找。',
  'Look again': '重新查找',
  'port {port}': '端口 {port}',
  'It is not in the list': '不在列表中',
  'Port or address': '端口或地址',
  'An address is for another device here, such as http://192.168.1.20':
    '地址用于您网络中的其他设备，例如 http://192.168.1.20',
  Continue: '继续',
  Name: '名称',
  'Who can visit?': '谁可以访问？',
  'People with an Aperio account': '拥有 Aperio 账户的人',
  'They sign in to your server first': '他们需要先登录您的服务器',
  'Anyone with the password': '知道密码的任何人',
  'You choose a user name and a password': '由您设置用户名和密码',
  Everyone: '所有人',
  'Whoever has the address, without signing in': '知道地址的任何人，无需登录',
  'User name': '用户名',
  Password: '密码',
  'Every file in this folder can be opened, hidden ones too.':
    '此文件夹中的每个文件都可以被打开，包括隐藏文件。',
  Address: '地址',
  'Leave it empty and the server gives you one': '留空则由服务器分配',
  Share: '分享',
  Save: '保存',
  'Change what is shared': '更改分享的内容',
  // Servers
  'Your servers': '您的服务器',
  'Another server': '另一台服务器',
  'Leave it empty to keep the one there is': '留空则保留现有的',
  'Through a proxy': '通过 proxy',
  'Address of the proxy': 'Proxy 地址',
  'Only for a network that has no other way out, as in some offices':
    '仅用于没有其他出口的网络，例如某些办公室',
  'Or make a token on the dashboard and press "Open in Aperio Desktop" there.':
    '或者在仪表盘中创建 token，然后点击“在 Aperio Desktop 中打开”。',
  'You are signed in to this server already. Use the new token from now on?':
    '您已登录此服务器。从现在起使用新的 token？',
  'Sign this computer in to this server? Only do it if you have just asked for it.':
    '要让这台计算机登录此服务器吗？仅当您刚刚发起此操作时才继续。',
  Close: '关闭',
  'Use the new token': '使用新的 token',
  'Sign in': '登录',
  'Sign out': '退出登录',
  'Signing out…': '正在退出登录…',
  'Sign out of {server}? Everything set up for it is deleted, and you need the token to come back.':
    '退出 {server}？为它设置的所有内容都会被删除，再次登录需要 token。',
  // While something is being done
  'One moment…': '请稍候…',
  'Your security software may be looking at Aperio first. It does that once.':
    '您的安全软件可能正在先检查 Aperio。它只会检查一次。',
  'Checking your file…': '正在检查您的文件…',
  'Checking the settings…': '正在检查设置…',
  'Opening a port on the server…': '正在服务器上打开端口…',
  // Notifications
  'Tell me when something stops working': '出现故障时通知我',
  'As a notification, when this window is not in front': '当此窗口不在前台时，以通知形式提醒',
  'The program behind it is not running any more.': '它背后的程序已不再运行。',
  'The connection to the server is lost. It is tried again and again.':
    '与服务器的连接已断开，正在不断重试。',
  'The computer that shares it is not connected any more.': '分享它的计算机已断开连接。',
  'It works again.': '已恢复正常。',
  // Requests
  'Last requests': '最近的请求',
  'Nobody has asked for anything yet. What the server answers from its cache is not listed.':
    '还没有人发出请求。服务器从缓存中提供的响应不会列在这里。',
  // A folder
  'It is a single-page app': '这是单页应用',
  'Every address in it opens index.html, as React, Vue and the like expect':
    '其中的每个地址都会打开 index.html，这是 React、Vue 等所需要的',
  'Page for what is not found': '找不到内容时的页面',
  'A file of this folder. Without one the browser shows its own':
    '此文件夹中的一个文件。不设置时浏览器显示自己的页面',
  // A public port
  'Most programs use TCP, and some games UDP': '大多数程序使用 TCP，部分游戏使用 UDP',
  'Open to people without Aperio': '也对没有 Aperio 的人开放',
  'A port of the server leads here, for a game your friends join':
    '服务器的一个端口会通到这里，适合朋友一起玩的游戏',
  'Port on the server': '服务器上的端口',
  Any: '任意',
  'Address people use': '供他人使用的地址',
  'The server’s': '服务器的地址',
  'The port has to be open in the firewall of the server too. If the server is behind Cloudflare or another CDN, enter its real address: they pass on websites only.':
    '服务器的防火墙也必须开放该端口。如果服务器位于 Cloudflare 或其他 CDN 之后，请输入它的真实地址：这些服务只转发网站流量。',
  'Anybody who finds the port can connect. Only share what asks for a password itself, or does no harm.':
    '任何发现该端口的人都可以连接。请只分享自身需要密码或不会造成危害的内容。',
  Forms: '表单',
  // The icon beside the clock
  'Open Aperio': '打开 Aperio',
  Quit: '退出',
  // Reasons
  'The server does not accept this token. It may be mistyped, expired or revoked.':
    '服务器不接受此 token。它可能输入有误、已过期或已被撤销。',
  'The server has no room for another connection right now.': '服务器目前无法再接受新的连接。',
  'This app and the server are from different releases. One of them has to be updated.':
    '此应用与服务器的版本不一致，需要更新其中一方。',
  'The server is missing a feature this needs.': '服务器缺少此操作所需的功能。',
  'This token may not decide who gets in. Ask whoever runs the server for one that may.':
    '此 token 无权决定谁可以访问。请向服务器管理员索取有此权限的 token。',
  'The server refused the connection.': '服务器拒绝了连接。',
  'The server cannot be reached. Check its address and your internet connection.':
    '无法连接到服务器。请检查它的地址和您的网络连接。',
  'Nobody is sharing this right now, or your token may not use it.':
    '目前没有人分享此内容，或者您的 token 无权使用它。',
  'The computer sharing this is not connected right now.': '分享此内容的计算机目前未连接。',
  'Another program on this computer is using this port. Choose another one.':
    '这台计算机上的另一个程序正在使用此端口。请选择其他端口。',
  'This token may not open public ports. Whoever runs the server can allow it.':
    '此 token 无权打开公共端口。服务器管理员可以授予权限。',
  'The server does not see this connection yet. Try again in a moment.':
    '服务器尚未看到此连接。请稍后重试。',
  'An encrypted connection cannot be open to everyone.': '加密的连接无法对所有人开放。',
  'The server has no public ports set aside for you. Whoever runs it can do that.':
    '服务器没有为您预留公共端口。服务器管理员可以进行预留。',
  'This port is not one of those set aside for you. Leave it empty to get one that is.':
    '此端口不在为您预留的端口之中。留空即可获得一个预留的端口。',
  'Something else on the server is using this port. Choose another one.':
    '服务器上的其他内容正在使用此端口。请选择其他端口。',
  'All of the public ports set aside for you are in use.': '为您预留的公共端口已全部被占用。',
  'Enter the port that should be open on the server.': '请输入要在服务器上打开的端口。',
  'The server could not open the port.': '服务器无法打开该端口。',
  'This server is too old to open public ports. It has to be updated.':
    '此服务器版本过旧，无法打开公共端口，需要更新。',
  'These settings cannot be used.': '这些设置无法使用。',
  'That is not an address. It looks like http://192.168.1.20:8080.':
    '这不是地址。地址的格式类似 http://192.168.1.20:8080。',
  'This is shared already.': '此内容已在分享中。',
  'These have fields of their own above. Take them out of the settings.':
    '这些设置在上方有单独的字段。请将它们从设置中移除。',
  'This file cannot be read.': '无法读取此文件。',
  'Aperio stopped unexpectedly and is starting again.': 'Aperio 意外停止，正在重新启动。',
  'This app could not start a part of itself. Security software may be holding it back.':
    '应用无法启动自身的一个组件，可能被安全软件拦截了。',
  'Enter the address of your server.': '请输入您的服务器地址。',
  'That is not an address. It looks like aperio.example.com.':
    '这不是地址。地址的格式类似 aperio.example.com。',
  'Enter your token.': '请输入您的 token。',
  'Give it a name.': '请输入名称。',
  'Choose a program, or enter its port.': '请选择一个程序，或输入它的端口。',
  'There is no such page in this folder.': '此文件夹中没有这个页面。',
  'This link does not work. Make a new token on the dashboard and try again.':
    '此链接无效。请在仪表盘中创建新的 token，然后重试。',
  'This was switched off in the settings of Windows. Switch it on there, under Apps, Startup.':
    '此项已在 Windows 设置中关闭。请在“应用”下的“启动”中重新开启。',
  'That folder does not exist any more.': '该文件夹已不存在。',
  'Enter a user name and a password.': '请输入用户名和密码。',
  'A user name cannot contain ":", and neither one can contain "${".':
    '用户名不能包含“:”，用户名和密码都不能包含“${”。',
  'A port is a number up to 65535.': '端口是不超过 65535 的数字。',
  'Choose what to use.': '请选择要使用的内容。',
  'A secret cannot contain "${".': '密钥不能包含“${”。',
  'That is not an address. It looks like photos.example.com.':
    '这不是地址。地址的格式类似 photos.example.com。',
}
