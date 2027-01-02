# 与 Slint 版的行为差异及修正

只记录有明确用户可见差异、并有意修复或暂时保留的项目；普通组件实现差别不在此重复。

## ← → 搬进内容区，与面包屑合成导航条；顶栏只留侧栏开关（2026-12-27，用户要求）

- 旧行为：全局顶栏从左到右是「◫ 侧栏开关 · ← 后退 · 工作区 › 页面标题」，前进没有可见入口；鼠标侧键不处理；内容区顶部没有路线指示。后退按钮与它影响的区域隔着一整行顶栏，视线要在窗口最上和内容区之间来回跳。
- 新行为：顶栏 40px 内只剩侧栏开关（和右侧系统窗口按钮），其余整段是窗口拖动区；右栏顶部新增 40px 内容导航条，从左到右为 `[←][→] │ 工作区 › 当前标题`，与「全部笔记」标题共用 18px 左内距。箭头 30×30、圆角 6px、字体字符 16px、按钮间距 4px；箭头默认前景 `fg-muted`，hover 底色 `bg-elev2` 且前景提到 `fg`，禁用时只降到 35% 不透明度并保留占位（不 `display:none`，面包屑不会横向抖动）；面包屑用 `fg` 的 84% 透明度、比箭头亮一档，`›` 保持 `fg-muted`；箭头与面包屑之间是 1px × 16px 的 `border` 竖线、左右各 16px，把「历史导航 | 层级导航」分成两段。tooltip 为「返回 · Alt+←」「前进 · Alt+→」；`→` 的可用性来自新增的 `NavigationHistory::peek_forward`（前进栈为空或目标页已删除即禁用）。鼠标侧键（XBUTTON1/2，GPUI 已映射为 `MouseButton::Navigate`）在窗口根节点接到同一导航历史。从设置页按历史箭头离开时会先关闭设置，避免箭头看起来没反应。历史步进时内容区做 150ms 的横向滑入 + 淡入：后退从右侧 16px 进来（向左收位），前进从左侧进来（向右收位）。
- 理由：用户 2026-12-27 给出浏览器地址栏模型和样式参数，要求把 ← → 搬到内容区顶部与面包屑合成一组，用 1px 竖线切开两段语义；顶栏最左只留侧栏开关，不再让两个孤立图标挤在一起；并明确禁用态必须保留占位。
- 已知边界：箭头用字体字符而不是矢量描边图标（沿用用户 2026-12-26「不要自绘，用现成的」的结论），16px 字号的笔画粗细随主题字体略有差别，未做 1.5px stroke 的几何等价。导航条没有做 Tab 焦点与 focus-visible 蓝框：本应用的工具按钮均不是 Tab 停靠点，键盘路径是 Alt+←/Alt+→（另有鼠标侧键）。
- 验收：`view_tests::the_content_navigation_arrows_walk_the_page_history`（首帧两条箭头都有位置，空前进栈时 `→` 仍占位；后退到笔记主页；主页空历史再点不动；连开两页后 `←` 回到前页、`→` 再回到刚退出的页、再点前进栈为空时不动）、`the_content_navigation_bar_follows_the_ui_scale`（隔离库里写 `gpui.ui-scale=1.5`，箭头为 45×45，位置 `(sidebar_width+18, 45)` 与 `(sidebar_width+52, 45)` 均按 1.5 缩放，防的正是旧自绘按钮把 bounds 再乘一次 `px` 的错）、`peeking_back_matches_going_back`（新增前进侧：空栈无目标、后退后 `peek_forward` 与 `step(true)` 一致、目标页删除时两者都跳过）、`the_title_bar_window_buttons_are_the_systems_and_close_saves_first`（顶栏只剩 `(8, 4.5)` 的侧栏开关；箭头在内容区、`sidebar_width+18` 处，30×30）；`cargo test --locked --bin quire-gpui -- --test-threads=1` 151 项、`cargo fmt --check`、`cargo build --release --locked` 通过，隔离新库 `--smoke-test` 退出码 0（71 个检查点，测试库已删除）。0.1.50 随 workshop 出包并替换运行中的 0.1.49（WM_CLOSE 落盘 → 结束旧进程 → 起新实例）；PrintWindow 实拍一张界面缩放 150% 的 1536×864 画面：顶栏只剩侧栏开关，内容导航条在侧栏右侧、空历史时两条箭头保留占位并变暗，竖线与 `工作区 › 笔记` 可见。hover 与 tooltip 外观未验证。

## 标题栏：后退按钮；窗口按钮交还系统（2026-12-26，用户要求）

- 旧行为：标题栏没有可见的后退入口，页面历史只能靠 Alt+←/→ 或 Ctrl+K；窗口三个按钮是字体字符 `−`/`×` 加描边方块，三块区域交给 Windows 的标题栏机制（`WindowControlArea::Min/Max/Close`）；侧栏开关是字体字符 `◫`，悬停底和标题栏左侧的轨条同为 `bg-elev`，侧栏打开时看不出悬停。
- 新行为：侧栏开关右侧加一个「后退」按钮（28×28，里面是字体字符 `←`），走和 Alt+← 完全相同的导航历史：从页面退到上一个访问，历史为空时退回笔记主页；已经在主页且身后没有历史时箭头变暗、点击无效。侧栏开关和后退按钮的悬停底改用 `bg-elev2`，在轨条上和收起后的深色栏上都看得见。窗口三个按钮保持原样：系统处理的区域 + 字体字符，右内边距 8px、按钮间距 6px 都没动。
- 中间撤回的一版（同日）：曾把窗口三个按钮和两个图标改成应用自绘的矢量线条（canvas 路径，点击也由应用处理）。它在用户的组合——界面缩放 150% + 200% 显示缩放——下坏掉：三个窗口图标被画到窗口右边缘之外，完全看不见；后退箭头画到了“工作区”文字上，而点击区域还在原位。根因：`view.rs` 里的 `px` 是 `quire_gpui::ui_scale::px`，已经乘过界面缩放；自绘时用元素 bounds 算出的逻辑坐标又被 `px` 乘了一次，越靠右、越靠下偏得越多。界面缩放 100% 时两个因子恰好抵消，所以之前的验证（都在 100% 下做）没有发现。用户要求“不要自绘，用现成的”，自绘代码全部删除。留下的只有 `set_main_window_maximized` 改为投递 `ShowWindowAsync`（smoke 路径仍在用；同步 `ShowWindow` 在回调里触发时 gpui 取不到新边界）。
- 理由：用户 2026-12-26 要求“把上一个页面的跳转加回去，但得弄好看一点”，指出“最小化、关闭窗口那些按键的设计很难看”；自绘版部署后反馈“最小化、最大化关闭啥的，我都看不到……不要自绘，用现成的”，并指出后退按钮画出来的位置和能点的位置不一致。
- 已知边界：系统的悬停高亮仍按 Windows 自己的标题栏按钮几何绘制，界面缩放离开 100% 后它和应用的按钮区域对不齐——这是旧版就有的观感，按用户要求保留现成机制，本轮没有调。
- 验收：`view_tests::the_title_bar_back_button_returns_to_the_previous_page`（首帧就在；新工作区点一下到笔记主页；主页上空历史再点不动；连开两页后点一下回到前一页）、`the_title_bar_window_buttons_are_the_systems_and_close_saves_first`（三个区域 38×40、间距 6px、右缘距窗口 8px；侧栏开关在 (8, 4.5)，后退按钮在其右 32px；`system_close`——系统关闭消息的落点——启动关闭、状态回到「已保存」，绕开实例锁直接读库能看到关闭前写下的内容）、`peeking_back_matches_going_back`。`cargo test --locked --bin quire-gpui -- --test-threads=1` 150 项通过。
- 真实窗口（发布版，隔离库，2026-12-26）：鼠标事件直接投递给测试窗口、用 `PrintWindow` 取应用自己的像素，不动系统光标。覆盖五种组合：界面缩放 100%/150% × 显示器缩放 200%/125%/100%，其中 150% + 200% 另测了按最大化窗口外扩的几何。每种组合里，开关、后退箭头和三个窗口字符都落在各自悬停区域的正中；Windows 自己的命中测试在三个窗口按钮上分别返回 8/9/20（最小化/最大化/关闭），在后退箭头上返回 1（客户区）；在 150% + 200% 下对箭头位置投递点击，视图退到笔记主页。带窗口的隔离 `--smoke-test` 在最终构建上通过（退出码 0，71 个检查点，新建的 `%TEMP%` 库）。

## 打字与连删卡顿：页面树和反向链接不再每帧重算（2026-12-26，用户反馈）

- 旧行为：`Workspace::render` 每帧重建侧栏页面树，而且对**每一行**都把全部页面过一遍 `Session::can_move_page_under`（它内部又为每个祖先线性搜一遍列表）来算拖放来源，复杂度是页面数的三次方；侧栏关着时这些计算照跑。同一帧还在 UI 线程同步查两次 SQLite（反向链接计数，面板打开时再查一次列表），而后台保存写的是同一个 `Mutex<Connection>`（`synchronous=FULL` 的 WAL 提交带 fsync）——保存落盘期间，任何一帧都卡在等连接锁上。状态栏的字数/字符数也在每个显示「已保存」的帧里重扫全文。
- 新行为：页面树每帧只走一遍（`PageForest`：一次建好索引、显示用的子序列表和前序区间，拖放判定变成区间比较），侧栏关闭或正在收起动画时不建树，收藏/最近行同理。反向链接的计数和行改为后台线程读取后缓存，只在三种会让答案变化的时刻刷新：切换页面（在 render 里按页面 id 识别——session 换页的路径比视图跟踪的多）、打开面板、保存落盘之后；render 不再查库。字数统计改在保存落盘和换页时算。
- 理由：用户 2026-12-26 反馈“打字或者删除过快，界面会卡顿，估计是别的操作阻塞了，可能是保存”。探针（debug 测试构建，每次按键含一帧）复现：1 页 5ms、101 页 42ms、201 页 129ms、401 页 626ms，三次方增长；修复后同一探针 1 页 4ms、101 页 27ms、201 页 47ms、401 页 129ms、1001 页 366ms，近似线性。这些都是未优化构建的读数，release 会快得多；机器有其它负载时复测会偏高（同一构建的 401 页后来复测到 167–181ms）。
- 已知边界：页面行仍是每帧给每个页面建元素（没有虚拟化），上千页时每帧还有一笔与页数成正比的开销；带数据库视图的页面，记录查询仍在 render 里同步读库（本轮未动）；同步任务（`ExportSnapshot`/`ApplyRemote`）仍在 UI 线程上做整库快照/合并。真实库上的手感待用户确认。
- 验收：`view_tests::page_forest_answers_what_the_session_answers`（差分：拖放判定、是否有子节点、根是否可放、三种隐藏集合 × 两种展开方式下的行序，全部与原算法逐项一致，样本含嵌套、模板页、悬空父节点、模板父节点、父节点成环）、`backlinks_follow_the_open_page_from_a_background_read`（换页先清零、后台读回计数 1、开面板读回行、再插一条引用经保存后计数 2）、`document_word_counts_tally_every_block`；`cargo test --locked --bin quire-gpui -- --test-threads=1` 150 项、`cargo test --locked --lib`（跳过既有的 `sync_merge_applies_remote_organizer_changes_and_persists_shadow`）74 项全部通过，`cargo fmt --check` 通过；`cargo build --release --locked` 通过（1m43s），发布版 `--help` 与隔离库 `--dump-state` 正常退出。带窗口的隔离 `--smoke-test` 在最终构建上通过（退出码 0，71 个检查点，新建的 `%TEMP%` 库）。

## 正文里的子页面行可直接拖动排序（2026-12-26，用户要求）

- 旧行为：父页面正文里的子页面行只能点击打开；要移动位置只能在悬停时把指针移到左侧 42px 的手柄上，行本身拖不动，用户反馈“子文档在父文档中没法移动位置”。
- 新行为：子页面/链接行本身就是一个块拖拽源，和左侧手柄走同一套 `EditorBlockDrag`：拖到某一行上插入到该行之前，拖到底部空白区（`document-drop-tail`）落到页面末尾；链接行、未选目标的“选择目标页面”行、目标已删除行同样可拖。页面锁定时不启动拖拽；点击（不移动）仍然打开页面，行尾的链接换目标按钮和选择器交互不变，悬停手柄保留。
- 理由：用户要求正文内的子文档可以像普通块一样移动；只给悬停手柄提供拖动不够直观。
- 验收：新增 GPUI 测试 `a_page_row_is_a_drag_source_and_moves_through_the_block_path`（悬停手柄存在、页面块参与 `can_move_block_to`、移动路径后顺序改变），并复跑 `a_page_row_is_one_clickable_line` 与 `a_link_row_keeps_its_page_picker_collapsed_until_asked` 确认点击/选择器未被拖拽影响；`cargo test --bin quire-gpui -- --test-threads=1 --skip the_two_sidebar_groups_collapse_independently` 143 项通过（该侧栏布局测试单独运行通过，连跑时既有偶发失败），lib 74 项通过，Release 构建与隔离 `--smoke-test` 通过。

## 笔记/任务列表内搜索（2026-12-26，用户要求）

- 旧行为：笔记区没有自己的搜索入口；任务区只在左侧导航栏放一个 32px 的浅底输入框，占位文字“搜索任务…”看起来像普通文字，不像按钮；页面搜索浮层点一条结果后关闭并清空查询，无法连续点看结果。
- 新行为：笔记/任务区标题行右侧各有一个描边按钮式筛选控件——笔记叫“搜索”，任务叫“搜索任务”；点击在列表上方展开搜索行（放大镜 + 输入框 + 有内容时的“×”），再点收起。查询属于列表筛选：点笔记/任务行不会清空输入或恢复未过滤列表，切换笔记/任务标签会清空查询但保留展开状态。任务导航栏里原先那个浅底搜索框移除。页面搜索浮层（Ctrl+P）保持原来的“选中结果即关闭”行为。
- 理由：用户要求搜索像 Notion 的筛选一样留在列表里，点结果不丢搜索；同时把任务区只有文字、看不出是按钮的搜索入口改成明确的可点击控件。
- 验收：新增 GPUI 测试 `the_notes_search_is_a_toggle_that_survives_clicking_a_result`（展开、过滤、点结果后查询/输入/过滤列表保持、选中结果）和 `the_task_search_is_a_header_toggle_not_faint_nav_text`（旧导航输入框消失、标题按钮展开/收起、清除查询）；`cargo test --bin quire-gpui -- --test-threads=1` 143 项、lib 74 项（跳过既有的 `sync_merge_applies_remote_organizer_changes_and_persists_shadow`）通过，Release 构建与隔离 `--smoke-test` 通过。

## 旧库子页面补行与单行页面块（2026-12-25，用户要求）

- 旧行为：修复前写入的库里，侧栏已有父子关系但父页面正文没有对应页面块；正文里的页面块是一张带独立标题、`打开页面`、`更改目标` 的卡片，未选目标时还常驻一列“选择目标页面”。
- 新行为：
  - 首次用本版本打开旧库时做一次修复（`gpui.page-body-blocks-v1` 标记，只跑一次）：每个缺正文行的子页面补一个页面块；父页面里已有的“选择目标页面”空页面行优先被填入该子页面，不产生第二行；页面块在其它页面时随页面移动到当前父页面；数据库记录对应的页面不算子页面，不进入正文。锁定父页面跳过并保留标记未完成，下次打开再试。
  - 新建/导入的带父页面子页面、复制出的子页面、拖拽/缩进改父级，都在写入时同步维护正文行。
  - 页面块改为一行：`▤ 页面标题`，整行可点击打开页面，悬停整行高亮；不再有单独标题和“打开页面”按钮。页面块（拥有子页面）不再提供“更改目标”；链接块在行尾保留一个小的 `⇄`，点开才展开目标选择，选完收起。未选目标的页面/链接行显示为单行“选择目标页面”，点击才展开候选列表；候选列表只在展开时读取页面表，不再依赖命令面板是否打开（此前该列表在没有打开命令面板时为空）。
- 理由：用户要求与 Notion 一致——子页面在正文里应是一行，而不是卡片加按钮；旧父子关系也要补上，不能只有新拖拽有效。
- 验收：新增 `opening_a_pre_fix_library_backfills_page_body_rows_once`、`page_body_repair_adopts_an_unresolved_row_instead_of_duplicating`、`a_page_row_is_one_clickable_line`、`a_link_row_keeps_its_page_picker_collapsed_until_asked`；会话测试 9 项、`cargo test --bin quire-gpui -- --test-threads=1` 141 项通过，Release 构建与隔离 `--smoke-test` 通过。另把当前真实库用 SQLite online backup 复制到 `%TEMP%` 的测试副本后执行同一打开路径：副本里唯一缺失的子页面“健身basic”被填入父页面原有的“选择目标页面”行（块 1000000930），已有行“钱的作用”未重复，标记写入；未改动真实库。已知既有失败 `sync_merge_applies_remote_organizer_changes_and_persists_shadow` 在改动前的 HEAD 上同样失败。

## 子页面进入正文与“页面”插入（2026-12-25，用户要求）

- 旧行为：侧栏把页面拖到另一页下面只改树的父子关系，父页面正文里看不到这个子页面；正文 “＋ / 页面” 只是把当前行转成页面块，然后让用户“选择目标页面”。
- 新行为：拖拽改父子关系时，在同一批写入里把子页面做成父页面正文末尾的页面块（已有页面块则随页面移动，不会重复出现）。正文 “＋ / 页面”、“/页面” 和“转为页面”直接在当前行新建未命名子页面并转换为页面块；新页面为空行时标题为“未命名”，有文字时用这行文字作标题。侧栏“新建子页面”同样补上正文页面块。撤销只恢复页面块所在行（文字/类型/引用），新建的页面留在树里，与侧栏新建页面的不可撤销语义一致。
- 理由：用户要求与 Notion 一致——子文档要出现在父文档正文，添加时直接生成新文档而不是选择已有页面；旧版 Slint 的 `create_page_block` 本身也是创建新子页面，GPUI 此前漏接了这条语义。
- 验收：新增隔离 SQLite 测试 `page_tree_drop_puts_the_child_page_into_the_parent_body`、`page_block_insertion_creates_a_child_page_in_place`、`page_block_insertion_defaults_the_title_and_rejects_child_owners` 和 GPUI 视图测试 `the_page_slash_row_creates_a_child_page_in_the_body`；`cargo test --bin quire-gpui` 137 项通过，Release 构建成功，隔离 `--smoke-test` 在拖拽后断言父页面正文出现子页面块并通过。已知既有失败 `sync_merge_applies_remote_organizer_changes_and_persists_shadow` 在本次改动前的 HEAD 上同样失败，与本项无关。

## 整理区布局与笔记新建入口（2026-10-16）

- 移除笔记平铺/列表切换和工具展开/收起按钮；复制全部与指令入口直接显示。回收站入口统一放在整理区导航栏。
- 右侧整理区取消额外的圆角外框和笔记列表底色，内容直接使用可用窗口区域。笔记列表模式下隐藏“看起来像输入框”的捕获卡片，右下角悬浮“＋”会直接创建并打开可编辑的空白笔记。
- 用户反馈原笔记平铺入口不需要、回收站位置不合适、工具折叠控件多余、笔记新建入口不直观，且右侧外框形成多层套框。
- 验收：未运行构建或桌面交互验证。

## 页面块悬停与拖动预览（2026-10-16）

- 页面块原先悬停时显示插入、拖动、颜色、复制/删除、排序和更多等快捷按钮；现在移除整排按钮，块自身保留轻微 hover 高亮，右键块打开原有上下文菜单。
- 拖动从块内容区域直接开始，拖动预览改为主题适配的半透明卡片并增加柔和阴影，接近 Notion 的淡化拖动态。GPUI 0.2.2 没有元素高斯模糊 API，因此以透明度和阴影表达虚化层次。
- 验收：未运行构建或桌面拖放验证。

## GPUI 任务详情分层（2026-10-16，用户确认方案）

- 原任务详情把优先级、重复、日期输入和所有“移至清单”按钮常驻展开，描述和子任务又各有背景块，任务标题与内容不够突出。
- 按用户确认的方案，顶部为完成勾选框、可编辑标题、菜单和关闭；日期/优先级/重复点击后只展开一个设置区，支持方向键、Enter 和 Escape。描述和子任务改为连续编辑区，当前清单与标签作为次要信息，底部固定保留“复制内容和 ID”和可展开的编号/唯一 ID/创建修改时间。删除继续走原有任务菜单与可撤销回收站路径。
- 所有修改仍通过既有编辑草稿和 core 服务保存；更改属性前提交标题、描述与子任务草稿。修正编辑子任务时同一输入实体同时出现在编辑行和新增行的问题。默认按 midnight 深色主题开发、预览和验收。
- 验收：最终 Release 构建 55.03 秒，EXE 26,343,936 字节；隔离 Release smoke 验证属性选择、草稿保留、日期校验、移动清单、宽/窄详情构建与 Escape 焦点恢复；任务 CRUD、完成、回收站及撤销重做持久化回归通过。日志位于 `.scratch/task-detail-smoke/app.stderr.log`。另用隔离样例库在 1280×800、midnight 实窗点击检查优先级展开、详细信息展开及滚动固定底栏，编号、唯一 ID 和 UTC 时间可读；修正窄任务列表的“回车创建”提示溢入详情区域。真人 IME 和跨 DPI 体验不包含在本次检查内。

## 整理区笔记与任务详情面板（2026-10-16）

- GPUI 笔记详情原先是覆盖在卡片列表上的窄浮窗，未显示笔记标题，操作只有图标且缺少明确层级；任务详情也没有把任务标题作为主要编辑入口显示出来。
- 按用户要求整理为贴齐右边缘的详情侧栏，笔记标题、标签、正文和评论分区更清楚，置顶/转待办/删除操作改为带文字的轻按钮；任务详情增加醒目的标题编辑栏，并与列表区分隔。标题继续通过现有编辑草稿和自动保存路径写回。
- 验收：Release 构建 `cargo build --release --locked --target-dir target-measure` 成功（45.70 秒）；`cargo fmt --check` 与 `git diff --check` 通过。未做真人桌面视觉/鼠标回归。

## 同步与 MCP 设置长文本折行（2026-10-16）

- Slint 参考图显示同步状态和 MCP 段落在 560px 对话框右边界被硬裁切，部分字符缺失且不显示省略号。GPUI 设置页承载动态设备名、同步诊断、日志和 MCP 令牌，长值也必须受对话框内容宽度约束。
- GPUI 为同步/MCP 两个内容列和长状态字段加 `w_full`/`min_w_0` 约束；令牌展示仅在每 12 个字符间加入零宽断行点，复制配置仍使用原始令牌。
- 验收：隔离 Release GUI smoke 注入长同步状态/监听诊断和 MCP 状态，并实际渲染同步与 MCP 设置 tab；没有做真人窗口逐像素截图对照，因此视觉行高与最终换行位置仍待 P7 对照验收。未访问真实用户库。

## 主题与侧栏过渡状态回收（2026-10-16）

- 旧版动画到时自然结束并恢复界面输入；GPUI 原先在 220ms 插值完成后仍保留透明主题遮罩和侧栏过渡状态，可能影响主窗口命中与侧栏卸载判断。
- 现在动画开始时递增序号，220ms 插值后留 20ms 渲染缓冲，再清理对应状态；快速反向切换时用线性插值计算当前侧栏宽度作为新动画起点，旧任务只在序号仍匹配时清理，不能提前移除较新的动画层。
- 理由：完成态应回归普通可交互窗口，动画临时层不应成为长期状态。
- 验收：全新 `%TEMP%` SQLite Release GUI smoke 快速反向触发主题与侧栏过渡，断言新侧栏动画起点等于旧动画当前插值宽度、旧定时器不会提前清除新状态，并在最终期限后断言主题遮罩/侧栏过渡均已清除、侧栏最终展开且主题恢复。确定性测试覆盖线性插值中点、反向终点与边界。Release build 用时 46.06 秒；未采集本次构建峰值内存，完整性能对比仍按用户要求留待功能收尾。

## 任务清单操作入口（2026-10-15）

- 旧版把清单改名、改色和删除放在每行的统一“⋯”锚定菜单里。
- GPUI 现由统一“⋯”菜单提供重命名、颜色和删除清单；颜色打开含九种非默认颜色的子页，并可返回主菜单，Escape 逐层返回或关闭。菜单与颜色子页改用 GPUI anchored 浮层并由窗口边缘自动避让；菜单取得键盘焦点后，上下键循环选择、Enter/Space 执行，颜色子页也可键盘浏览；Escape 关闭主菜单时恢复打开前焦点。改名支持 Enter/失焦提交、Escape 取消和空名称校验，改名与改色各是一条 organizer 历史记录，可 Ctrl+Z/重做并持久化。
- 点击锚定菜单或颜色子页外部会关闭菜单；Escape 在颜色子页中先回到菜单，再次关闭并恢复打开前焦点。保留差异：统一 OverlayHost 与对其他弹层的统一点击外关闭/焦点回收仍未完成。
- 验收：隔离 ScratchDir 测试验证更新、空名称拒绝、undo/redo 和 SQLite 重开；Release 窗口 smoke 覆盖菜单焦点获取/ Escape 焦点恢复、菜单/颜色子页状态、外部关闭状态迁移，并调用 Workspace 改名和选色验证撤销/重做。鼠标打开后键盘操作由该窗口路径验证；真实鼠标命中/外部点击事件尚未自动化点验。未访问真实用户库。

## 页面选项与编辑器浮层外点关闭（2026-10-15）

- 页面选项面板提供页面图标与封面操作；点击面板以外会关闭页面选项，并一并收起其打开的图标候选。图标面板、正文块颜色选择器、块操作菜单和页面搜索面板也会在外部按下时收起；处理被延迟到当前鼠标事件结束，避免目标控件被卸载后丢失该次点击。
- Calendar/Timeline 的日期轴属性选择菜单、数据库表格单元格中的 Select/Relation/Files 菜单、看板 Select/Status 选择器，以及列、筛选、分组选项面板都会在外部按下时收起；关闭筛选面板时清理未提交的筛选编辑状态。
- 各菜单仍由各自页面状态管理，没有统一 OverlayHost。设置、速记草稿、JSON 指令三个模态对话框、页面搜索和命令面板现在保存并恢复打开前的 GPUI 焦点；Ctrl+F 查找关闭时聚焦当前命中块；锚定菜单和其他弹层的焦点回收策略尚未统一，真实窗口的点击命中仍需桌面验收。
- 页面选项浮层现在在打开时取得 GPUI 焦点；Escape 先关闭已打开的图标子面板，再次 Escape 关闭浮层并恢复原焦点。点外关闭会清除临时焦点记录但保留用户点击目标的焦点；Release smoke 覆盖浮层渲染与焦点恢复。
- 验收：Release 构建与隔离 GUI smoke 通过，既有速记、托盘、MCP、窗口状态路径继续通过。smoke 未模拟新增弹层的真实指针命中；锚定/定位与真人鼠标交互仍待桌面验收。

## 正文块拖放排序（2026-10-15）

- 旧版：从块手柄发起拖动，在目标块上方或下方释放；界面在合法目标位置画强调色落点线，core 拒绝跨越父子子树边界的非法重排。
- GPUI：拖动经过目标行上半区时显示行上缘落点线并放到该行之前；下半区显示行下缘落点线并放到该行之后。文档尾部留白区仍可追加到末尾。GPUI 复用 `MoveBlockTo` 与只读合法性校验，保留子树结构、单步撤销/重做和编辑焦点。
- 保留差异：精确半区命中、嵌套子树边界的真实鼠标效果尚未手动验收；拖动尾部支持追加。
- 验收：隔离 Session 测试验证合法/非法落点、重排顺序、undo/redo 与数据库重开；未访问真实用户库。

## 编辑器块移动快捷键（2026-10-16）

- 旧版声明了 `Ctrl+Shift+↑/↓` 块移动操作，但普通块先匹配无修饰键的上下导航分支，后面的修饰键移动分支不可达；GPUI 此前只有块悬停箭头和拖放。
- GPUI 现在让该快捷键优先路由到现有 `MoveBlock` 操作，沿用页面锁定检查、core 撤销历史和当前块焦点恢复；输入法组合期间忽略快捷键，避免打断未确认的文字。这样修复了旧快捷键在普通块上被导航分支截获的问题。
- 验收：同一 core 块移动 Session 覆盖顺序、撤销/重做与数据库重开；`cargo test --locked -j 8`、`cargo check --locked -j 8`、Release build 与隔离 GUI smoke 通过。快捷键真人按键验收尚未做。未访问真实用户库。

## 整理区回收站彻底删除与清空（2026-10-15）

- GPUI 修正前：笔记和任务可以进入回收站、恢复，但没有逐项彻底删除或清空当前类型回收站的入口。
- 新行为：回收站每行显示恢复和彻底删除；列表标题操作可清空当前笔记或任务回收站。core DeleteNote/DeleteTask 经 organizer 历史执行，单项删除和整批清空都可 Ctrl+Z 恢复；清空作为单个批次撤销项。
- 理由：补齐旧版回收站的两个必要管理操作，同时避免误删后无法恢复。
- 验收：隔离库测试覆盖笔记/任务单项删除、整批清空、撤销/重做与重开持久化；隔离 Windows Release smoke 实际调用 Workspace 操作路径并验证完整行为，未访问真实用户库。

## LAN 出站同步的 socket 超时（2026-10-15）

- 旧路径：GPUI 把 `SyncWith` 交给锁定的 quire-core transport；虽然调用方为 snapshot/附件传入 60–120 秒 timeout，core 建连后仍把读写 idle timeout 固定为 30 秒。
- 新路径：保留 core Engine 的 UDP 发现、入站 HTTP server、同步 job、snapshot wire format 与 merge；GPUI 自有出站 worker 按每个操作把 5/60/120 秒配置用于 TCP connect/read/write，维持相同 pull → merge → push 协议。
- 理由：大型 snapshot 或慢速附件链路不能被一个更短的硬编码 idle timeout 截断；不修改共享 quire-core revision，也不改变 Slint 端。
- 验收：单测检查 120 秒 timeout 同时设置到 socket 读写，并以 loopback 假 peer 执行完整 info/snapshot/attachment/push 往返；双 Session 集成测试、74 项全量测试、Release build 与隔离 GUI smoke 通过。真实设备网络仍待验收。

## 页面历史导航与 HTML 外部打开（2026-10-15）

- GPUI 原先没有页面历史后退/前进或选择本地 HTML 并交由浏览器打开的入口。
- 新行为：Alt+←/→ 在最近 50 个页面访问之间切换；Ctrl+K 可筛选“后退”“前进”和“在浏览器中打开 HTML…”。无效/已删除历史项会跳过；系统无法启动默认文件处理程序时状态栏显示错误。HTML 选择器只接受 `.html`/`.htm`。
- 理由：恢复旧版已有的导航与 HTML 预览动作；复用操作系统默认处理程序，不把文件内容导入 Quire。
- 验收：纯历史栈测试覆盖连续重复项与 50 项上限；编译、全量测试与 Release smoke 验证记录见 DELIVERY-STATUS。本地文件选择器及不同浏览器注册情况未在自动 smoke 中实际点击验证。

## 页内查找的虚拟列表远端命中（2026-10-15）

- GPUI 修正前：查找结果计数扫描整页可编辑块；导航仅在命中块的 TextInput 已挂载时选区，因此视口外结果显示在计数中但不会滚动或选中。搜索还会把折叠子树中的可编辑文本计入结果。
- 新行为：仅在当前页结构上可见且可编辑的块中搜索；导航按稳定 BlockId 对应的列表索引滚动，重复等待直到虚拟行编辑器挂载，再选中 UTF-8 命中范围并聚焦。
- 理由：计数和可导航结果必须一致；虚拟化只延迟编辑器创建，不应让整页后半段无法查找。
- 验收：隔离 Release 窗口在 1000 个合成块中查找屏幕外第 500 条，验证目标行被挂载并选中完整文本范围；`cargo test`、`cargo check` 与格式检查通过。未读取真实用户库。

## 速记窗口尺寸、置顶与候选列表布局（2026-10-15）

- 旧版：`ui/components/QuickNoteWindow.slint` 以 560×340 打开、最小 360×220、无边框且始终置顶；标签候选列表最多 148px，文本区保持至少 56px。
- 修正前 GPUI：以 440×270 打开，Windows `WindowKind::PopUp` 仅创建 tool window，并不设置 topmost；编辑区最小 120px，候选展开时会挤压整张卡片。
- 新行为：默认尺寸调整为 560×340；Windows 创建后调用 `SetWindowPos(HWND_TOPMOST, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)`，macOS 继续使用 GPUI PopUp 窗口层级；输入区最小高度降为 56px，在候选最多 148px 时为标题、提示与按钮保留布局空间。补齐可拖动标题区、关闭按钮、快捷键提示和草稿字数。
- 理由：速记是 Alt+N 从其他应用唤起的短暂输入面板，必须保持可见，且候选弹出时不能遮掉提交操作。
- 验收：Windows dev `cargo check -j 8` 通过；Windows release `cargo build --release -j 8` 通过；release 程序在全新临时库运行 `--smoke-test`，窗口成功启动并保存后退出。topmost 与候选展开布局尚待真人桌面验收。

## 速记入口的 GPUI 实体重入修复（2026-10-15）

- 旧版：速记入口在编辑器/托盘/全局快捷键触发后打开独立窗口，候选由当前整理区标签提供。
- GPUI 缺陷：打开速记时，GPUI 正在更新 Workspace；新窗口的同步构造闭包又读取 Workspace 生成标签候选，违反 GPUI 实体不可重入约束，导致速记窗口触发 panic。
- 新行为：在调用 `open_window` 前，从当前 Session 读取并生成候选列表，再将值传给新窗口；新窗口构造不再重入读取 Workspace。编辑仍订阅速记输入事件，提交回到唯一 Workspace Session。
- 理由：恢复旧版已有的速记入口行为，并避免托盘/快捷键触发时崩溃。
- 验收：release 隔离库 smoke 真正创建速记窗口、经 TextInput 编辑事件写入正文、走窗口提交路径、验证标签和重开读回；`cargo test` 与 Release 构建通过。真人托盘点击/Alt+N 仍待桌面交互验收。

## 整理区 JSON 指令批次（2026-10-16）

- 旧版：笔记和任务页签均可打开“指令…”面板，粘贴 AI 返回的 `{"operations":[...]}`；逐项报告成功/失败，整个成功子集经一个 `exec_all` 历史项提交，因此一次 Ctrl+Z 撤销整个批次。
- GPUI：已提供同类入口、页签专属示例复制、多行 JSON 输入、操作说明、逐项执行计数、错误保留与关闭后焦点恢复。Session 通过 core organizer 操作持久化笔记/任务的创建、编辑、标签、评论、回收站及任务完成/移动/优先级/截止日期/子任务。
- 当前差异：GPUI 与旧版一样保留成功子集、逐项报告失败；Session 暂存各 core-backed 操作的 apply/revert changes，最后合成一条 organizer undo entry。无效操作不会变更；一次 Ctrl+Z 撤销本批所有成功操作，Ctrl+Shift+Z 重做整批。
- 验收：隔离 SQLite Session 测试覆盖 note 多操作、task 创建及子任务/状态组合的一次撤销和重做，以及失败计数与重开读回；Release GUI smoke 挂载输入浮层、验证错误 JSON 保留原稿，再运行创建笔记的 JSON 并确认关闭。真人鼠标/键盘操作仍待用户桌面反馈。未访问真实用户库。

## 整理区笔记与任务行菜单（2026-10-16）

- 旧版笔记行提供“⋯”菜单并支持长按；GPUI 笔记行/卡片现在提供“⋯”和鼠标右键两个入口。菜单包括打开详情、复制正文/标题及唯一 ID、置顶、转任务、移入回收站。GPUI 用右键作为桌面长按以外的入口；回收站继续显示恢复和彻底删除按钮。
- 旧版任务行菜单提供打开、复制、完成状态和回收站操作；GPUI 任务行现有相同菜单，并保留原有勾选快捷入口。回收站/多选时菜单关闭，沿用原来的恢复/彻底删除与批量操作。
- 验收：隔离 Release smoke 挂载两种菜单并调用笔记置顶、任务完成动作；`cargo test --locked` 与 Release build 通过。菜单真实鼠标坐标、右键输入和外点关闭仍待真人桌面验收。未访问真实用户库。

## 页面树右键菜单键盘操作与焦点恢复（2026-10-16）

- GPUI 页面树右键菜单此前仅支持指针选择，关闭后没有明确恢复打开前焦点的路径。
- 现在菜单打开时记录并接管键盘焦点；上下键在十个页面操作间循环选择，Enter/Space 执行当前操作，Escape 关闭并恢复原焦点。页面操作继续复用现有 Workspace/core 命令路径。
- 验收：边界/环绕由菜单选择器单测覆盖；全新 `%TEMP%` 库 Release smoke 通过页面菜单打开、焦点接管、渲染与 Escape 焦点恢复的窗口路径。此 smoke 没有模拟真人右键坐标或物理键盘输入；这些桌面命中仍待候选验收。未访问真实用户库。

## 固定侧栏入口菜单键盘操作与焦点恢复（2026-10-16）

- GPUI 固定侧栏工作区、笔记、任务、搜索和设置入口此前的右键菜单只支持指针选择，没有可见键盘选择状态或关闭后的焦点恢复路径。
- 菜单打开后现在接管焦点；上下键循环高亮当前入口可用的操作，Enter/Space 执行，Escape 关闭并恢复原焦点。点击菜单外关闭时保留用户点击目标的焦点。
- 验收：全新 `%TEMP%` 库 Release smoke 覆盖设置入口菜单打开、焦点接管、渲染和 Escape 恢复。自动 smoke 不合成物理右键或按键事件，真实桌面命中仍需用户反馈；未访问真实用户库。

## 整理区笔记与任务行菜单键盘操作（2026-10-16）

- 整理区笔记/任务行的“⋯”和右键菜单原先只有鼠标操作；键盘焦点没有进入菜单，Escape 也没有恢复路径。
- 现在打开菜单会接管焦点；上下键循环选择当前菜单动作，Enter/Space 执行，Escape 关闭并恢复打开前焦点。普通笔记/任务菜单和回收站“恢复/彻底删除”菜单均按各自的动作顺序导航；菜单外点击继续聚焦点击目标。
- 验收：隔离 Release smoke 覆盖笔记置顶、任务完成、菜单焦点接管与 Escape 恢复。自动 smoke 没有合成物理右键/按键；真实桌面命中仍待用户反馈。未访问真实用户库。

## 编辑器块操作菜单键盘操作（2026-10-16）

- 编辑器块“⋮”菜单此前只支持指针操作，菜单和转换/图片宽度/移动页面子页没有键盘选择或焦点恢复路径。
- 现在菜单取得 GPUI 焦点；上下键循环高亮当前菜单项，Enter/Space 执行，Escape 从子页返回主菜单，再按 Escape 关闭并还原打开前焦点。复制、转换、颜色、删除、粘贴、图片宽度和移动页面沿用既有操作。
- 验收：隔离 Release smoke 覆盖块菜单打开、挂载渲染与 Escape 焦点恢复；自动 smoke 没有合成真实物理按键或鼠标，方向键/动作需候选桌面验收。未访问真实用户库。

## 编辑器块颜色选择器键盘操作（2026-10-16）

- 块文字/背景颜色色板此前只能用鼠标点选，弹出色板时没有焦点目标或关闭时的焦点恢复。
- 色板现在接管焦点并标记当前键盘色块；方向键循环移动，Enter/Space 应用颜色，Escape 关闭并恢复原焦点。菜单外点击关闭仍将焦点留在点击目标。
- 验收：隔离 Release smoke 覆盖色板打开、渲染和 Escape 焦点恢复；自动 smoke 未合成物理键盘输入，颜色选择的 OS 输入路径仍可由用户实际使用后反馈。未访问真实用户库。

## 数据库筛选子面板键盘操作（2026-10-16）

- 数据库筛选的属性、比较运算符和选项子面板此前只能用鼠标选择，打开时也没有明确键盘焦点与返回路径。
- 筛选面板现在接管焦点；子面板支持方向键循环高亮、Enter/Space 选择，Escape 返回规则面板，再次 Escape 关闭并恢复原焦点。菜单外点击关闭会保留目标控件的焦点；规则变更仍走原有 core-backed 数据库视图持久化操作。
- 验收：隔离 Release smoke 覆盖筛选面板打开、渲染和 Escape 焦点恢复；自动 smoke 未合成物理方向键或点击，真实桌面输入仍可由用户后续反馈。未访问真实用户库。

## 数据库分组选择器键盘操作（2026-10-16）

- 数据库视图的分组属性选择器此前只能用鼠标选择，打开后焦点也没有转交给选择器。
- 选择器现在接管焦点；上下键在“无分组”和支持分组的属性间循环，Enter/Space 应用选择，Escape 关闭并恢复原焦点。切换到筛选或列面板时先正确关闭分组弹层并还原其焦点。
- 验收：隔离 Release smoke 覆盖分组选择器打开、渲染和 Escape 焦点恢复；自动 smoke 未合成物理方向键或鼠标，真人操作可由用户后续反馈。未访问真实用户库。

## Embed 卡片地址编辑

- 旧版 Embed 是链接卡片，地址存放在块正文中；点击卡片进入同一正文输入，标题和可打开地址由当前输入派生。
- GPUI 现在允许 Embed 块编辑地址：点卡片聚焦地址输入，编辑时保持卡片高度；离开输入按正常文本编辑路径防抖保存并进入撤销历史。标题与地址显示、允许的 http/https/mailto 外部打开行为不变。
- 验收：隔离 Session 测试验证地址修改、撤销/重做、flush 与 SQLite 重开；Release GUI smoke 确认 Embed 输入实体挂载并能取得焦点。卡片真人鼠标命中与中文输入体验尚待桌面回归；未访问真实用户库。

## 数学块编辑

- 旧版数学块在阅读状态显示公式预览，进入编辑后可直接编辑 LaTeX 源文。
- GPUI 现在允许点击公式卡片切换到同一块正文的输入框，未编辑时继续由 core 数学子集生成 Unicode 预览；编辑输入沿用常规块的撤销/重做与持久化路径。
- 验收：隔离 Session 测试覆盖源码修改、撤销/重做、flush 与 SQLite 重开；Release GUI smoke 验证预览与聚焦输入可先后渲染。实际鼠标命中及 IME 输入仍待桌面回归。
# 托盘版本提示与整理区笔记卡片（2026-10-16）

- GPUI 托盘图标此前只显示固定的 `Quire`；笔记卡片悬停时同时显示置顶、删除和菜单，且卡片标题没有固定的单行布局，窄宽下会被操作区挤压。
- 托盘提示现在使用 `quire-{版本号}(gpui)`。普通笔记卡片显示单行省略标题，悬停只显示“⋯”菜单；置顶继续显示在元数据行，回收站只显示恢复与彻底删除。
- 验收：源码对照 Slint 整理区卡片的标题/菜单和回收站动作；`cargo fmt --check` 与 `git diff --check` 已运行。未做桌面鼠标回归或构建验证。
# 任务平铺看板高度约束（2026-10-16）

- 旧行为：任务看板列采用 `h_full()`，但横向滚动容器没有明确高度；GPUI 无法稳定解析列及卡片列表的可用高度，平铺视图中任务卡片可能不可见。
- 新行为：横向滚动容器占满任务内容区并设置 `min_h_0()`，让列和卡片滚动区域有确定的高度约束。
- 理由：修复用户反馈的任务平铺视图没有正常显示任务。
- 验收：未运行构建或桌面验证；布局修复仍需在应用中确认。

## 文档编辑焦点与侧边栏选中态（2026-10-16）

- 旧行为：整理区打开时，“笔记”或“任务”侧边栏项保持选中，即使键盘焦点已经进入文档编辑器。
- 新行为：文档块输入获得焦点后，侧边栏不再显示“笔记/任务”的选中态；焦点离开文档后按整理区当前页恢复。
- 理由：同一时刻只应有一个区域呈现为当前焦点。
- 验收：未运行构建或桌面验证；需在应用中确认文档输入焦点与侧边栏选中态切换。

## 深色渐变与整理区卡片层次（2026-10-16）

- 旧行为：窗口根背景直接使用渐变画笔，渲染时可能被压平成首个颜色；任务列表行透明，难以和页面背景区分。
- 新行为：用全窗口背景图层绘制 `bg` 到 `grad2` 的渐变；笔记卡片保留抬高底色，任务列表行使用抬高底色和完整边框，悬停切换到第二层底色。
- 理由：让四套渐变主题在整个窗口可见，并使笔记、任务卡片从背景中清楚分离。
- 验收：`cargo fmt --check`、`cargo check --locked` 通过；未做桌面视觉回归。

## 笔记列表时间流与概览侧栏（2026-11-05）

- 旧行为：笔记列表沿用居中卡片流，窄内容列之外没有笔记概览；标签过滤留在整理区左侧导航。
- 新行为：笔记列表改为横向时间行，时间/操作区固定在左侧、正文摘要占据主体；桌面宽窗口右侧显示近 7 天数量、标签总数和可点击的标签/排除操作。笔记列表态隐藏整理区内部导航，让工作区主侧栏与笔记流直接衔接。
- 理由：按用户提供的笔记界面参考图调整布局层级与信息密度。
- 验收：`cargo fmt -- src/view.rs` 与 `cargo check --locked -j 8` 通过；未做截图像素对照或真实鼠标回归。运行窗口仍使用隔离的 `%LOCALAPPDATA%\\QuireGPUI\\quire.db`。

## GPUI 版本显示名（2026-11-05）

- 旧名：`quire-0.1.0(gpui)`。
- 新名：`quire-gpui-0.1.0`，统一用于主窗口、速记窗口、托盘提示、Windows 文件描述/产品名和安装器版本名。
- 验收：Release EXE 文件属性读回 `ProductName=quire-gpui-0.1.0`、`FileDescription=quire-gpui-0.1.0`；运行窗口标题读回相同值。

## 新建笔记与发送提示（2026-11-05）

- 笔记页浮动“＋”现在打开新建笔记浮层；浮层采用更宽的编辑区、标题说明、标签快捷提示和独立发送按钮。提交笔记或速记后显示 2.6 秒成功 toast，取消仍丢弃草稿。
- 版本升至 `0.1.1`，主窗/速记窗/托盘/Windows 产品元数据继续使用 `quire-gpui-0.1.1` 格式。
- 验收：`cargo fmt --all -- --check`、`cargo check --locked -j 8`、`cargo build --release --locked -j 8` 通过；Release EXE 读回 ProductName/FileDescription `quire-gpui-0.1.1`、FileVersion `0.1.1.0`。未运行自动化测试或真人桌面视觉验收。

## 笔记操作入口、多选与手动排序（2026-11-05）

- 旧行为：笔记卡片和详情面板显示复制、置顶、转任务、删除等按钮；多选仅由工具栏按钮进入；笔记不能拖动调整顺序。
- 新行为：卡片与详情操作收进右键菜单；右键菜单可进入多选，之后右键笔记切换选中状态；笔记卡片可拖放排序，顺序记入 GPUI 设置。编辑仍使用标题/正文/标签输入的自动保存流程。
- 理由：减少卡片上的操作按钮，并让多选和整理动作可由右键完成。
- 验收：`cargo check` 通过；未做桌面鼠标、拖放或中文输入回归。

## 笔记详情交互与界面修正（2026-11-05）

- 笔记列表首击只选中，再次点击同一条才打开详情；关闭详情保留选中项。详情占据主工作区，隐藏列表列，避免显示成侧栏。
- 新建笔记提交后不再自动预选，确保下一次点击仍遵循首击选中规则；“已发送”提示改为高对比深绿底白字并延长到 4 秒。
- 任务列表新增右下角浮动“＋”按钮；移除标题栏窗口控制左侧的搜索按钮。
- 版本升至 `0.1.2`，应用显示名使用 `quire-gpui-0.1.2`。
- 验收：`cargo fmt --all`、`cargo check --locked -j 8`、`cargo test --locked -j 8`、`cargo build --release --locked -j 8` 通过；使用隔离临时数据库完成真实窗口验收，确认 toast、首击/二击行为、全宽详情、任务加号和标题栏布局。

## 页面悬停操作与版本更新（2026-11-05）

- 页面树条目悬停时不再显示快捷操作按钮，页面管理操作继续通过右键菜单访问。
- Cargo patch 版本升至 `0.1.3`；窗口和 Windows 产品标识格式为 `quire-gpui-0.1.3`。
- 验收：格式检查、编译检查和 Release 构建通过；确认页面行仍保留右键菜单事件。

## 回车输入与提示收敛（2026-11-05）

- Enter 创建新段后立即补齐输入事件订阅，再设置焦点，确保新段的连续输入正常到达工作区。
- 热键占用静默降级；同步设置页隐藏非致命监听冲突警告。
- 版本升至 `0.1.4`，应用标识使用 `quire-gpui-0.1.4`。
- 验收：编辑器键盘事件单测与 `cargo check --offline -j 8` 通过；桌面真人验收被用户的 Escape 中断。

## 编辑器输入补全：代码块多行、快捷键与鼠标选区（2026-11-06）

- 旧行为：GPUI 代码块按 Enter 会拆成两个代码块，无法键入多行代码（旧版编辑器 `single-line: block.kind != 8`，代码块是唯一多行块）；Ctrl+L 打开链接编辑器与 Ctrl+M 切换行内数学标记两个旧版快捷键缺失；双击无法选词、三击无法全选块；代码块内 Tab/Shift+Tab 无效果。
- 新行为：代码块 Enter 经普通输入路径插入换行（斜杠/提及菜单打开时仍优先解析），Up/Down 仍按行导航并可越过块边界；新增 `ctrl-l`（打开链接编辑器，行为同工具栏"链接"按钮）与 `ctrl-m`（切换 Math 标记，需非空选区）；双击按 UAX#29 选词（词内点击选词、词边界点击优先闭合词、点在多字节字素如 emoji 内部选中该字素、非词字符选中单个字素），三击选中整块文本；代码块 Tab 写入两个空格、Shift+Tab 删除光标前至多两个空格（不越过行首），均走普通编辑与撤销路径。
- 理由：对齐旧版已声明的多行代码行为并补齐文档编辑的常规键盘/鼠标能力。
- 验收：新增单测覆盖词选区边界（含 CJK 单字成词、emoji 字素回退、文本末尾闭合词）、ctrl-m/ctrl-l 按键分发、多行 Tab/Shift+Tab 与单行 Tab 事件分流、双击/三击选区、`enter_splits_block` 类型判定；`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与全量 `cargo test --locked -j 8`（123 项）通过。真实鼠标双击与中文输入体验仍待桌面真人回归；未访问真实用户库。

## 单实例交接与速记窗口行为（2026-11-06）

- 旧行为：GPUI 版重复启动同一数据库会直接弹"此库已被另一个 Quire GPUI 实例打开"错误框，正在运行的实例（可能藏在托盘）毫无反应；速记窗口以 Windows 原生 TOPMOST 置顶，切到其他应用时仍悬浮在最上层；速记窗口和笔记页"新建笔记"浮层在 Esc/×/Alt+F4 关闭后直接丢弃已输入草稿，重开从零开始。
- 新行为：启动时按数据库路径哈希创建命名管道 `\.\pipe\quire-gpui-show-<hash>`，第二次启动检测到同库实例即通过管道发送 show 并静默退出，运行中的实例收到 ShowMain 事件恢复并激活主窗口（与托盘"显示主界面"同一路径）；不同数据库（隔离 smoke、并行工作区）各用各的管道互不干扰。速记窗口不再置顶，按普通窗口层级处理；速记窗口 Esc/×/Alt+F4 与笔记浮层 Esc/×关闭时把未发送草稿（含速记未落库的 pending note id）缓存进工作区，再次打开优先恢复缓存草稿（覆盖标签预填），提交成功后清空缓存。
- 理由：对齐旧版 Slint 的单实例 pipe 交接行为；按用户要求速记窗口不应常驻最上层，且误关不应丢字。
- 验收：新增单测覆盖管道名按库稳定且互异、真实命名管道 loopback（监听线程→客户端写入→ShowMain 信号）与无监听时的 false 返回、草稿缓存仅保留非空白文本；`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与全量 `cargo test --locked -j 8`（127 项）通过。真实桌面双开、托盘唤回与 Alt+F4 场景待真人验收；未访问真实用户库。

## 文档排序模式：右键移动入口改为专门排序（2026-11-06）

- 旧行为：块右键菜单带"移动到页面…"子菜单逐块移动；正文拖拽与文本选择混在同一手势里，没有块选择概念，批量移动无从谈起。
- 新行为：右键菜单的移动入口换成"排序…"，进入整页**排序模式**——顶部出现模式条（拖动块调整顺序 · 点击块选中 · 已选 N 块 · 全选 / 移动到… / 完成），排序模式下块行整体可拖（复用既有 EditorBlockDrag 与落点线）、点击变为选中/取消选中（输入不再抢焦点），选中块经"移动到…"页面列表批量移动到目标页；Escape 或"完成"退出，切换页面自动退出。批量移动走新增的 `Session::move_blocks_to_page`：跳过已被祖先覆盖的选择、任一规划失败整体放弃、全部移动合并为**单条可撤销历史**并一次落盘。
- 理由：按用户要求把文档内移动统一为排序模式 + 单选/多选批量移动，右键菜单不再承担移动职责。
- 验收：新增 Session 单测（父子同选只移动父、单步 undo/redo、flush 重开读回目标页）与菜单动作表单测（无移动项、以"排序…"收尾、键盘索引一致）；`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与全量 `cargo test --locked -j 8`（130 项）通过。真人拖拽与批量移动待用户在场时验收（启动会触发防火墙弹窗，按用户要求未运行）。

## 整理区工具条按钮只剩空壳（2026-11-06）

- 旧行为：`toolbar_chip(label, color, active, palette)` 只设样式、从不把 `label` 放进 Div，笔记/任务工具条的 11 处调用点也都不再补 `.child(...)`，于是"复制全部""指令…""最新创建 ⌄""多选""＋清单""清空回收站"等按钮全部绘成约 20×10 的空描边胶囊，只剩边框和悬停底色，读不出任何动作。
- 新行为：`toolbar_chip` 末尾追加 `.child(label)`，胶囊按文字宽度撑开，11 处调用点一次修复；文字仍走 `text_size(px(11.))` 与传入色，active 态的描边/底色不变。
- 理由：该 helper 的注释写明"每个工具条动作都走这里"，丢掉入参是纯缺陷，不是与旧版的设计差异；旧版 Slint 对应位置始终显示按钮文字。
- 验收：新增 `view::view_tests::toolbar_chip_lays_out_the_label_it_is_given`，在同一窗口里并排渲染"复制全部"与空标签两颗胶囊，用 `debug_bounds` 读实际布局宽度并要求带字的那颗 >1.5×空壳（实测 47.0 vs 20.0；修复前两者同为 20.0，门直接红）。隔离库实拍对照：同一笔记页修复前工具条为四颗空胶囊，修复后四颗分别显示"复制全部/指令…/最新创建/多选"。`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与全量 `cargo test --locked -j 8`（132 项）通过；真人鼠标点击这些按钮的验收仍待用户在场时补。

## 侧边栏与整理区分隔条拖拽：按下即崩、只跟一帧（2026-11-06）

- 旧行为：三处宽度拖拽（侧边栏右边缘 6px 手柄、任务页列表与详情之间的分隔条、数据库表格列头分隔线）都在 `on_mouse_down` 事件处理器里调用 `window.on_mouse_event` 注册全局 move/up 监听。gpui 的 `Window::on_mouse_event` 内部断言"只能在 paint 期间调用"，从事件处理器调用在 debug 构建里直接 panic——真机在侧栏边缘按下左键，进程当场退出（release 构建不 panic，但 `Frame::finish` 不保留 paint 之外注册的监听器，监听器只活一帧，第一次 move 之后手柄就不再跟手，光标一旦离开 6px 也彻底失联）。
- 新行为：按下只做"上膛"（置 `sidebar_resizing` / `organizer_list_resizing` / `database_column_drag`），`render` 在存在上膛拖拽时把一层铺满视口的透明 `resize-overlay` 追加为根节点最后一个子节点，`on_mouse_move` / `on_mouse_up` / `on_mouse_up_out` 全挂在这层自己的元素监听上——`div` 每帧 paint 会重新注册自己的监听器，所以整条拖拽链跨帧存活，光标跑出 6px、跑出窗口、在任意位置松手都能收尾。move 与 up 共用 `update_resize_drag` / `finish_resize_drag`：侧栏 200–480 clamp 后写 `gpui.sidebar-width`；任务分隔条 240–(整理区宽−380) clamp 后写 `gpui.organizer.task-list-width`（笔记态那支写 `gpui.organizer.note-detail-width`，钳的是详情列宽）；数据库列宽按千分比（60–1060）写回视图定义，失败落状态条"数据库列宽保存失败：…"并置 error。三处都 `schedule_save(true)`。启动读取 `gpui.sidebar-width` 也补了同一 200–480 clamp，脏值不再撑破布局。
- 理由：不是设计差异，是用错了注册通道。gpui 里唯一能跨帧存活的监听器是元素自己 paint 时注册的那批；6px 手柄本身抓不住整段拖拽，必须有一层覆盖全视口的元素替它接管 move 与 release。
- 验收：新增三道门（隔离库，`gpui::test` + `debug_bounds`/`simulate_mouse_*`）。`sidebar_resize_handle_keeps_tracking_the_cursor`：按下手柄后连投 40/80/120px 三次 move，要求每一步宽度都比上一步大 >1px（只活一帧的监听器会让第一步动、后两步原地不动，留下 `[300.0, 300.0, 300.0]` 这种台阶），最终宽度 = 起始 + 120（实测 380.0 vs 260.0+120），松手后 `gpui.sidebar-width` 读回 `380.0`；把 `resize_drag_active` 改成恒 `false` 的变异体立刻红在 `each move must widen the panel: [260.0, 260.0, 260.0]`。`organizer_list_handle_keeps_tracking_the_cursor`：先 `create_task` 让任务详情打开（分隔条只在"详情打开 + 双栏 + 非看板"时渲染），同一手法拖 120px，`organizer_task_list_width` 320.0→440.0 且 `gpui.organizer.task-list-width` 读回 `440.0`；两条变异分别红在"each move must widen the task list: [320.0, 320.0, 320.0]"与"releasing the divider must persist the dragged width: left None, right Some("440.0")"。`sidebar_resize_handle_tracks_on_the_task_page`：切到任务页后侧栏手柄仍能逐步变宽（侧栏是共享壳层，笔记页/任务页共用同一手柄）。真机（debug 构建、默认库、PID 104136）用 PostMessage 投 OS 级左键：修复前同一坐标按下即 panic 退出；修复后按下 x=257 手柄高亮出现在截屏 x=508–519（该窗口 192 DPI，截屏为输入坐标 2×，说明命中的正是手柄），连投三次按住左键的 move 把面板右边界从 503→589→669→749 推过去，宽度增量与光标输入增量都是 123（1:1 跟手），松手 `gpui.sidebar-width` 读回 `383.0`，再原路拖回读回 `260.0`；进程全程存活。`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与全量 `cargo test --locked -j 8`（135 项）通过。笔记页没有列表/详情分隔条：`organizer_single_pane = note_detail_open || …` 使笔记态永远是单栏，手柄条件不可满足，本轮按"不扩布局"处理，只把笔记分支的钳位留在共用函数里。真人手拖待用户在场时验收；未访问真实用户库以外路径。

## 视图状态不落盘：宽度记住了，开合与折叠归零（2026-11-06）

- 旧行为：侧栏宽度拖完写 `gpui.sidebar-width` 并落盘，但同一块界面上的其余选择全是内存态——`sidebar_open`（◫ 按钮、命令面板"显示/隐藏侧边栏"）、收藏/最近分组折叠、任务页"平铺/列表"看板开关，重启一律回到"侧栏打开 + 两组折叠 + 列表"。任务页另两个宽度设置 `gpui.organizer.task-list-width` / `note-detail-width` 启动读取只 `parse().ok()`，没像 `gpui.sidebar-width` 那样过滤非有限值：库里存进 `NaN`/`inf` 时 `clamp` 对 NaN 不生效，宽度带着 NaN 进布局，下一次拖拽的分隔条偏移再由它算出来并把 `NaN` 写回设置，越拖越坏。收藏/最近两个可点标题带 `cursor_pointer` 却没有任何 hover 底色，同列的收藏/最近页面行和"＋ 新建页面"都有。进回收站会把 `organizer_board_mode` 直接清零，退出回收站也不还原，用户"平铺"的选择就此丢失。
- 新行为：四个新键 `gpui.sidebar-open`、`gpui.sidebar.favorites-collapsed`、`gpui.sidebar.recents-collapsed`、`gpui.organizer.board-mode`，值沿用 `gpui.quick-note-on-start` 的 `"true"/"false"` 写法；`toggle_sidebar`、`toggle_organizer_board_mode` 加 `window` 入参以便走 `set_setting` + `schedule_save(true)`（与主题、宽度同一条保存路径，状态条同样显示"正在保存…"），收藏/最近的标题点击抽成 `toggle_favorites_collapsed` / `toggle_recents_collapsed`。启动读回统一走新增的 `bool_setting`：只认 `true`/`false`，`yes`/`1`/`TRUE` 这类脏值回默认而不是猜。两处宽度读取补 `.filter(is_finite)`（布局渲染期本来还会按视口再钳一次，这里只挡非有限值，不再另设上限）。回收站改为进入时隐藏看板列但不覆写设置，退出时按存储值还原——设置与字段不再互相说谎。收藏/最近标题补 `rounded(5)` 与 `hover` 洗色 `p.bg @0.35`，与其下方页面行同一档，不是新发明的浅色。
- 理由：与宽度拖拽同源。用户在一块壳层上做的选择应当活过重启，否则"记住了宽度、忘了开合"是自相矛盾的持久化；回收站那段是持久化的前提，否则字段和设置会出现一次没人选过的翻转。
- 验收：新增四道门。`the_view_toggles_record_their_choice_in_the_settings`：连点四处后要求设置表读出 `[Some("false"), Some("false"), Some("false"), Some("true")]`；把 `toggle_sidebar` 的键名改成 `gpui.sidebar-open-x` 立刻红在该门，把 `toggle_recents_collapsed` 的键名同样改掉则红在第三项 `[Some("false"), Some("false"), None, Some("true")]`。`a_reopened_workspace_restores_the_saved_view_choices`：用裸 `Session` 写四键 + `force_flush()` + `drop`（数据库是独占锁，释放后第二个工作区才按新进程的方式读文件），要求重建出的字段是 `(false, false, false, true)`；把启动字段退回硬编码 `sidebar_open: true` 红在该门，把 `favorites_collapsed` 退回 `true` 也单独红在该门（`(false, true, false, true)`）。`a_garbage_view_setting_reopens_with_the_default`：库里塞 `-1 / yes / 1 / TRUE / NaN / inf` 六行脏值，要求侧栏宽被钳回 200（不是丢弃）、任务列表宽落回默认 320、笔记详情宽回 `None`、三个布尔全回默认；删掉 task-list 的 `.filter(is_finite)` 后该门红在 NaN。`the_task_board_view_resumes_after_a_trip_through_the_trash`：平铺→进回收站（列必须收起来）→出回收站（平铺必须回来）；把退出分支还原成旧的无条件 `false` 红在该门。真机（debug 构建、`--db` 指向 `%TEMP%\quire-stateslice\quire.db` 的隔离库，三臂各起一次进程、PrintWindow flag=2 截 1280×800）：库里没有这些键时侧栏右边界稳定落在截屏 x=518（260 设计像素 × 该窗口 2× 采集，50 行采样里 40 行读到 518，另 10 行读到 958/956/782，那是居中正文列的边缘）；只写 `gpui.sidebar-open=false` 再启动，50 行扫描里有 40 行左半区已无边界带（读回 `-1`），余下 10 行是 704–740 与 522 两组正文列边缘；再写 `sidebar-open=true` + `sidebar-width=420.0` 启动，边界移到 x=838（≈420×2），说明宽度与开合走的是同一套启动读取。`cargo fmt --all -- --check`、`cargo check --all-targets --locked`（沿用此前 2 条 dead-code 告警）与全量 `cargo test --locked -j 8`（139 项）通过。真实用户库只读校验：本轮未写入，`settings` 表仍只有 `gpui.sidebar-width=260.0` 等原有行，四个新键缺席=下次启动仍是当前出厂表现。真人点侧栏 ◫、折叠收藏/最近、切平铺后重启的回归待用户在场时验收；`organizer_note_board_mode`（笔记平铺）在产线仍没有任何入口，只在 `--smoke-test` 里被直接赋值，本轮未加入口、未持久化。

## 块悬停导轨、页面面包屑与替换的整页撤销（2026-11-06）

- 旧行为：（1）文档块没有任何鼠标入口——两块之间插入只能把光标移到块尾敲斜杠，移动/删除只能右键开块菜单，指针扫过整页时正文左侧那条 42px 的槽一直是空的。（2）子页面打开后正文上方只有页面标题，看不出它挂在哪个页面之下，也没有回到父页的入口，父链只能去侧栏页面树里展开找。（3）Ctrl+F 查找栏早已存在（上一处/下一处/结果计数），但"替换"这一行是否参与布局无人管；`replace_all` 逐块调 `Session::replace(boundary = true)`，N 个块就往撤销栈压 N 条 `Entry`，而状态行同时写的是"Ctrl+Z 可撤销"——按一次 Ctrl+Z 只交还最后一个块，页面停在半替换态。（4）动作消息与保存态抢同一行：`schedule_save` 函数第一行就无条件把 `self.status` 覆成"未保存"（`immediate` 时"正在保存…"），350ms 后保存完成再覆成"已保存"，而渲染期只有 `status == "已保存"` 时才显示字数统计。本轮逐点数过：全库 11 处"（Ctrl+Z 可撤销）"消息里 10 处写在 `schedule_save` 之前——块粘贴 `src/view.rs:9206`、块移动 `9449`、任务完成 `13010`、任务移动 `13040`、结构块粘贴 `13299`、清单改名 `13320`、清单改色 `13350`、清单删除 `13371`、彻底删除 `13621`/`13643`，这些消息在屏幕上根本来不及出现；只有版本恢复 `14038` 后面不接保存，消息留得住。
- 新行为：（1）悬停导轨。指针所在行的行左缘外挂 `+`（12px）与 `⋮⋮`（11px），定位是 `absolute().left(px(-42.)).top(px(2.))`，不是行的 flex 兄弟；实测悬停前后同一行的 `origin.x` 与 `size.width` 完全相等，正文可读列宽不因 hover 变化。`+` 走 `insert_block_after_and_open_menu`（在该块后插一块，斜杠菜单开在**新块**上而不是被点的行），`⋮⋮` 走 `toggle_block_context_menu`（同一按钮第二次点击收起）。离开时导轨不立刻卸载：`document_rail_exit` 记下那一行，用 `Animation::new(MOTION_HOVER = 120ms).with_easing(rail_easing)` 淡出，`MOTION_HOVER_SETTLE = 140ms` 后才释放；淡出那一层只画裸字形，没有 `.id()`、没有监听器、没有 `cursor_pointer`，因此 gpui 不给它生成 hitbox——在它正上方连点两下，块数、斜杠菜单、块菜单全部不变。`rail_easing` 起步慢收尾也慢（`rail_easing(0.25) < 0.25`、`rail_easing(0.75) > 0.75`）且全程单调，不是线性。跨行移动时 enter 与 leave 两个事件按 paint 顺序到达、谁先谁后不定，`track_document_hover` 因此只处理"与自己那一行同名"的离开，绝不清掉别一行刚声明的 hover；释放计时器再带一个 `document_rail_exit_seq` 序号，旧淡出的定时器不许撤走更新的那一层。（2）页面面包屑。新增 `page_breadcrumb(pages, page)`，沿 `parent` 走到根、root-first 输出、不含当前页自身，`seen` 环检测 + 16 级封顶，父页悬空则回空轨道；渲染在标题上方一行（`.mb(px(10.))`），每段是 `breadcrumb-{PageId}` 可点元素，点击 `activate_page` 过去。轨道为空时整条元素不渲染、不占布局：实测根页正文行 `origin.y` 与"进子页 → 点面包屑回父页 → 回根"之后的读数精确相等。（3）替换。查找条的第二行（替换输入框 + 替换此处/全部替换）只在 `find_replace_open` 为真时进布局，展开时条高变大、其下正文整体下移，收起后条高与正文行 `y` 都回到展开前的值。`replace_all` 改为先起草每个块的新文本、再经新增的 `Session::replace_many(edits)` 一次写入：整页只压一条 `Entry { apply, revert }`、persistence 只记一次，marks 依新文本重排后并进同一条 revert 的头部，一次 Ctrl+Z 交还整页；`replace_current` 仍走单块 `replace`，一步撤销一处。（4）替换的两条成功消息改走浮条：`show_toast` 增加 `detail` 入参（原先第二行硬编码"笔记已保存到列表"，两个调用点同批补上该文案），替换写"已替换 N 处（M 个块）/ Ctrl+Z 可撤销"，4 秒自动收、`toast_generation` 守卫防旧计时器抹掉新条；`status` 那行交还给保存态。上面第（4）点的其余 10 处消息本轮未迁——它要改 10 个入口并先定"消息与保存态谁占这条线"的规矩，记在下面未决项里。
- 理由：导轨做成覆盖层而不是加一列 flex 兄弟，是因为后者会在每次 hover 时收窄可读正文列、让整页文字重排；淡出层必须"看得见但点不着"，否则用户在一个淡出周期内点下去的意图会被一层已经不属于它的透明控件吃掉。整页替换的撤销粒度不是新设计，而是那句状态文案已经许下的承诺——做不到就该改文案，这里选了改实现。
- 未决：`schedule_save` 与动作消息共用一个槽，是壳层设计缺陷而非本竖切引入；本轮只把自己新增的两条消息挪到浮条，其余 10 处（粘贴/移动/删除/清单改名改色删除/任务完成移动/彻底删除）仍会在写入的同一帧被"正在保存…/未保存"覆盖。要修得先定规则：要么这些消息一律走浮条（浮条需要通用化，现在它的样式与 `organizer-sent-toast` 这个 id 都还是"已发送"专用），要么状态行分两个槽（消息槽 + 保存态槽）。两种都超出"补界面功能与细节"的范围，等用户排期。
- 验收：新增 14 道门（隔离库 `gpui::test`，`cargo test --release --bin quire-gpui` 现有 93 项全绿，`--lib` 61 项全绿；全量 debug `cargo test --locked -j 8` 156 项 = 61 库 + 93 二进制 + 2 集成，全部 `test result: ok`）。`the_block_rail_follows_the_pointer_without_moving_the_text`：投真实 OS 级 mouse move，要求 `document_hover == Some(该行)`、rail 两项都在文字左缘之外且 `+` 不与 `⋮⋮` 重叠、同行 `origin.x/width` 悬停前后相等、未悬停行没有导轨；跨行后旧行的淡出层在 `MOTION_HOVER_SETTLE` 之后必须释放（这一步要显式 `advance_clock`：`run_until_parked` 从不推进假时钟，计时器会永远悬着——这是本轮踩到的夹具坑，写进夹具说明）。`a_leaving_rows_rail_fades_without_becoming_a_click_target`：淡出层必须仍在布局里（否则无可淡出之物）、仍在 gutter 内、与当前行的活动导轨并存，点它两下不得加块、不得开斜杠菜单或块菜单。`an_older_fade_cannot_cut_a_newer_one_short`：淡出跑到一半把指针挪回上一行，再走 60ms，要求旧的定时器不许释放新的那一层（`Some(second)`），到自己截止点才松手。`the_rail_insert_button_adds_one_block_and_opens_the_slash_menu`、`the_rail_handle_button_opens_the_block_menu_for_its_row`：真实点击量出来的行为。`the_replace_row_joins_the_layout_only_when_it_is_asked_for`：条高与正文行 `y` 的四段对照（闭合→展开查询行→展开替换行→收起→关条）。`replace_all_writes_the_page_as_one_undo_step`：3 处/2 块、一次撤销整页还原、浮条文案与 4 秒后自动收、同时 `status` 已回到"已保存"。`replace_current_writes_one_match_and_gives_it_back_on_undo`、`a_locked_page_answers_a_replace_attempt_out_loud`、`the_breadcrumb_walks_the_page_chain_and_back`、`page_breadcrumb_lists_ancestors_root_first_and_survives_a_broken_chain`（含环与悬空父页）、`apply_replacements_splices_every_match_highest_first`（多字节正反两向 + 一条"按低偏移先 splice 结果必然不同"的 control 腿）、`the_rail_fade_eases_rather_than_switches`（含线性曲线 control 腿）。八条源码变异逐条红在预期用例名上，且每条都先跑过逐字节相同的控制副本：去掉 `document_rail_exit_seq` 守卫→红在"the older timer may not release a fade that has nine frames left"；把合并 `Entry` 的 `revert` 换成空表→红在"a single undo has to give the whole page back"；替换行无条件渲染→红在"the replace row stays out of the layout until the user asks for it"；淡出层不挂载→红在"a fading rail must stay mounted"；面包屑把当前页也列进去→同时红在纯函数门与视觉门的"根页无轨道"；轨道条无条件占位→红在"根页无轨道"；插入按钮不再开斜杠菜单→红在"opens the slash menu on the block it just made"；把手点击传 `BlockId(0)`→红在"the handle opens the actions menu on its own row"。变异全部用 `cp` 还原并比对 sha256（还原当场：`src/view.rs` `a0f2288d…`、`src/session.rs` `4ee2ad9b…` 与变异前一致；此后又跑了一次 `cargo fmt --all`，它只改了 `src/view.rs`，所以现场重算的 view.rs 哈希已是 `5749de98…`，`4ee2ad9b…` 仍是 session.rs 的当前值）；fmt 之后 `cargo test --release --lib`/`--bin` 与全量 debug 各重跑一遍仍为 61/93/1/1 全绿，release 二进制重编后 `FileVersion` 仍读回 `0.1.18.0`（26,573,824 B、16:56:32）。0.1.18 运行时复测（release、1600×900、warmup 2s、8s@250ms、隔离库）：空壳两臂 WS 末值 119.5/119.2MB、峰值 146.9/146.6MB、Private 末值 90.3/89.9MB、静止 CPU 1.73%/2.30%，对 0.1.17 基线（120.4/106.8、150.2/136.6、91.2/83.3、2.5%/1.34%）无退化；10k 块新种库首臂读到 178.6MB/13.62% 高于基线（164.2/207.1、7.61%），补测一臂全新种库 160.1MB/207.0MB 峰值/139.7MB Private/2.88%、另两臂复用同一种子库 164.5/163.8MB、峰值 207.4/206.7MB、CPU 1.92%/1.54%，即 5 臂里 4 臂落回 0.1.17 基线带内，178MB/13.6% 那次未复现，判为刚写完 10k 块与四份备份后的落盘尾巴，不作为退化结论；hover 路径在静止场景不参与（无鼠标移动即无 `notify`）。真人鼠标在正文左缘扫动、按导轨插入与拖动、点面包屑回父页的实机验收待用户在场时补；本轮未读写真实用户库、未安装、未发布、未提交。

## 文档输入实体从整页常驻改为按视口封顶（2026-11-06）

- 旧行为：`sync_inputs` 与滚动处理器为打开页的**每一块**建并保留一个 `TextInput` 实体（`inputs: BTreeMap` + `input_subscriptions: HashMap`）。原注释解释这是故意的：视口外的块若在滚动回来时于 render（paint）回合重建，`cx.subscribe_in` 在渲染期注册永不触发，键入与回车会静默丢失——所以宁可整页常驻。0.1.14 已释放这些离屏实体的排版缓存，但实体本身、FocusHandle 与订阅槽仍全数常驻。
- 新行为：`inputs`/`input_subscriptions` 封顶到 `document_visible_range ± 120`（新增 `viewport_input_ids`）∪ 活动块 ∪ IME 组合中的块 ∪ 视口内表格单元格；滚动处理器同样按该窗口 retain，滚出即释放实体与订阅。离屏行需要渲染时由 paint 的 `ensure_block_input` 重建实体（渲染不需要订阅）；`focus`/`focus_selection` 在事件回合调用新增的 `ensure_input_subscribed`，给即将聚焦的块补齐实体 + 订阅——事件/异步回合注册的订阅才生效，这正是原来绕不开"整页常驻"的点，现改为"聚焦即补"。`±120` 是端选择：连续滚动的新行落在窗口内、且整页短于一屏加余量时行为与旧版逐块等价。随之删除唯一调用点已迁移的 `document_visible_block_ids`。
- 理由：闲置内存的归因（见 `docs/08-VALIDATION.md`「闲置内存现状」与 `benchmarks/results/idle-memory-2026-11-06/` 的探针文本）显示空白页 83MB 是渲染地板、整库约 30MB 属 quire-core 外部依赖，本层唯一能动的是这 1.08MB 文本被 10002 个实体放大成的约 18MB。实体数由视口而非页大小决定后，10k 块页 Private 末值从 130–160MB 降到 109–115MB（与"只建 80 实体"的 cap 理论下限 111–115MB 吻合），峰值从 153–169 降到 133MB，空白页 83.0→83.1/83.4 持平（小页零回归）。
- 未验证：真人滚轮连续滚动后在"刚滚入的行"上立即键入、以及组合期间滚动，未做真机验收；新门只覆盖事件路径。`±120` 未被规格钉死。版本仍 0.1.18（未自动 bump）。
- 验收：新增 `focusing_a_far_block_recreates_its_input_and_still_takes_text`——播种 200 块，断言第 199 块改前不在常驻窗口、常驻数远小于 200，`focus` 后经真实编辑事件写回模型为 `"typed"`；移除 `ensure_input_subscribed` 的变异体令该门红在 `"row 199"` ≠ `"typed"`。全量 debug `cargo test --locked -j 8` 157 项（61 库 + 94 二进制 + 2 集成）全绿；`cargo fmt --all` 后重编，release `FileVersion 0.1.18.0`、`view.rs` sha256 `262901feb4f021e6…`、exe 26,577,408B。未读写真实用户库、未安装、未发布、未提交。

## 侧栏搜索行从顶部移到最近组之后（2026-11-06）

- 旧行为：搜索行常驻侧栏顶部，夹在"Q 工作区"切换器与"笔记/任务"之间（`sidebar-panel` 的直接子级），带 `Ctrl P` 徽标。这个位置是 0.1.14「侧栏 Notion 式重排」落下来的，`docs/DELIVERY-STATUS.md` 0.1.14 条把它记成用户要求；本轮用户看图后明确这不是他要的位置。
- 新行为：搜索行移进 `page-list-scroll`，排在收藏/最近组之后、"工作区"分组行（`workspace-root-drop-target`）之前，行高 28、上间距 `mt(6)`，随页面树一起滚动，不再常驻顶部。点击仍走 `open_search(&SearchPages)`（与 Ctrl+P 同一个居中浮层），右键仍是固定菜单 index 3，行为一字未改，改的只是它在布局树里的位置。为让门能读坐标，给 `sidebar-organizer-notes`、`sidebar-organizer-tasks` 补了 `debug_selector`（`sidebar-search` 原本只有 `id`）。
- 理由：用户在本轮给出的三个去处里选了"侧栏保留但往下放"，顶部留给切换器与笔记/任务。代价写在脸上：搜索行进入滚动区后，页面树很长时它会被推出视野，鼠标入口不再常驻；Ctrl+P 与浮层本身不受影响。
- 验收：新增门 `the_search_row_lays_out_under_the_recents_group`——三页播种让最近组非空，断言 `笔记 < 任务 < 最近 < 搜索 < 工作区分组` 这五个真实 `origin.y` 的次序，再按布局上报的坐标点一次搜索行、断言 `search_open` 为真（证明搬进滚动区没把命中区搬丢）。变异自证：把该行整块搬回侧栏顶部（旧位置）后，该门红在预期断言上，报出 `recents 160, search 76, header 190`；还原后 `src/view.rs` sha256 与变异前一致（`2f723c7ea15f…`），门回绿。全量 debug `cargo test --locked -j 8` 158 项（61 库 + 95 二进制 + 2 集成）全绿，`cargo fmt --all -- --check`、`cargo check --all-targets` 通过。实拍：release 构建在隔离 `%TEMP%` 库、1280×800 真窗口 PrintWindow 截图，侧栏自上而下为 工作区 / 笔记 / 任务 / 搜索(Ctrl P) / 工作区分组 / 页面 / ＋新建页面，底部设置——该夹具库没有最近条目，所以搜索行紧贴任务下方 6px；真实库有最近组时它落在最近之后。
- 未验证：真实库里最近组展开、页面树很长时搜索行被滚出视野后鼠标是否还够得着（未做真机滚动验收）。已随 0.1.19 出包、装机并在用户真实库上实拍确认（`docs/DELIVERY-STATUS.md` 0.1.19 条）。
- 测量诚实性另记一条：本轮第一次全量 `cargo test --locked -j 8` 报 1 项失败，但当时的过滤管道把失败名洗掉了、没抓到；随后 5 次运行（含 bin 套件连续三次）全绿，无法复现。首要嫌疑是同步端口占用（测试日志里的 `os error 10048`）撞上上一轮运行的端口还没释放，未定位，不当作已解决。

## 两版共用一套数据后端与一次性导入（2026-11-06）

- 旧行为：GPUI 默认库在 `%LOCALAPPDATA%\QuireGPUI\quire.db`，与旧版的 `%APPDATA%\Quire\quire.db` 各一套；`AGENTS.md` 把「数据目录独立、绝不自动发现或迁移旧版真实库」写成硬规则，`--db` 只允许指向测试副本，两版对比靠手动导副本。用户 2026-11-06 改判：以后 slint 和 gpui 共用一套数据后端，原 slint 数据可以备份。
- 新行为（五件事，缺一不可成一套）：
  1. **默认库就是旧版那颗**。`shared_library_path`（`src/main.rs:30`）取 `%APPDATA%\Quire\quire.db`，`--db` 仍然优先（`src/main.rs:139`）。门 `the_default_library_is_the_one_the_legacy_desktop_already_uses`（`src/main.rs:555`）钉死这个字符串、断言路径里不含 `QuireGPUI`、且 `APPDATA` 缺失时回落到临时目录而不是当前目录。安装标识照旧分开（独立 AppUserModelID、独立安装目录、独立 exe），卸载只撤程序。
  2. **一次性合并命令 `--import-library PATH`**（解析 `src/main.rs:54`，互斥与前置校验 `src/main.rs:126-138`，报告 `src/main.rs:187-201`，实现 `src/session.rs:4402`）。它开真 Session、把源库整库并进目标库、打印 JSON（source/target 路径与 pages/blocks/notes/tasks/attachments 各自的 before/after，加 `imported_pages` 标题清单）后退出，不开窗口、不进事件循环。拒绝三种输入：源不存在、源就是本次要写的目标、源库此刻还有另一个连接挂着。
  3. **并发写门 `ensure_no_other_quire_holds_it`（`src/session.rs:119`）**。Windows 上以 `share_mode(0)` 独占试开 `<db>-shm`：SQLite 只在有连接 attach 到 WAL 期间持有那颗文件，所以这一步不需要旧版配合就能问出「对面是不是正在写」。`-shm` 无人持有（上次非正常退出的残留）时独占打开成功、库照常打开——这条检查不可能把自己锁死。非 Windows 直接返回 Ok。**它只覆盖 GPUI 一侧**：旧版代码未改，"GPUI 常驻时再开旧版"仍靠人工，`docs/RELEASE-AND-ROLLBACK.md` 与本文件都写明这一点。
  4. **合并分配器按两侧水位播种**（`src/session.rs:4016`，`let floor = |local, remote| local.max(remote)`）。merge 对被撞 id 的行是「renumber 到分配器的下一个值」，而另一批对端行原样保留自己的整数；分配器若只看本机水位，就会把一条被撞的行塞进另一条对端行正占着的 id，`SqliteRepository::apply` 撞 UNIQUE 并整批回滚。变异 M1（floor 只看 local）红在 `import_library_adds_the_other_librarys_pages_and_keeps_its_own`，报的正是 UNIQUE 约束。
  5. **内置模板按预设逐个播种**（`src/session.rs:897`，判据在 `924`）。旧版用它自己的设置键 `builtin-templates-seeded` 在同一颗库里已经播过 5 条（id 114-118），GPUI 原来只看 `gpui.templates-seeded-v1`，第一次打开共用库就会在用户页面旁边再摆一份重复模板。现在按 `page.template && page.title == preset.name` 逐条问，缺哪条补哪条。
- 语义（为什么合并只增不删）：`import_library` 走的是 LAN 同步那条现成引擎——`from.sync_export()` → `sync_apply_remote(..., shadow = None)`。core `merge.rs:365` 那条 `None if l.is_some() => Pick::Local` 保证影子缺席时「对端没有这一行」永远不读成删除，所以一次好心导入不会抹掉本机数据。模板页不走这条线：`sync_export` 按 `!page.template` 过滤（`src/session.rs:3908`、`3926`），导入的只有正文页。
- 依赖：两版的 `quire-core` 一并钉到 `1d6a357`（GPUI 原来在 `b73af89`，旧版已在 `1d6a357`）。这一版带来的正是共用后端要用到的三条：无影子时不把缺失读成删除、`BlockInserted` 批量 apply、`search_index::upsert_block` 跟上 `BlockMovedToPage`。两端 schema 同为 `CURRENT_VERSION = 30`、`migrations.rs` 逐字节一致。
- 理由：把导入写在同步引擎之上，而不是另写一套"复制行"的代码，是为了让 `block_children`、FTS 行、organizer 的 uuid 和附件指针由同一份已经过双向往返验证的实现负责；第二套实现只会带来第二种错法。默认路径改成旧版那颗而不是加一个"共享模式"开关，是因为用户要的是"以后都共用"，一个需要每次记得传的开关等于没有。
- 已知代价：两版现在共用同一目录里的 `mcp.json`（它描述的是当前活着的那个进程的端口），以及 `<db>.gpui.lock` 会落在旧版数据目录里；旧版原有的 `quire.db.bak1..5` 是合并前快照，而 GPUI 的损坏恢复按同名滚动备份，必须先把旧版那五份改名（`.premerge-20261106`，已执行），否则一次回滚就把这次合并抹掉。
- 两处本轮自纠，都按「先怀疑自己的验证脚本」处理：① 导入门第一次红（left 4 / right 3）不是实现错，是我的夹具算错——两侧库都带一颗 freshly seeded 的「未命名」页，merge 会把两边一致的行收敛，所以"页数增量"不是不变量；改成逐个标题到达 + 报告自身算术一致。② 合并后出现的重复模板页我一开始误判成导入缺陷，写了一个"导入跳过模板"过滤器，它的新门当场把真因照出来：`sync_export` 本来就不导出模板，重复来自 GPUI 的模板播种，而 `--dump-state` 绕过 Session 所以看不见播种。过滤器已完整回退，真修复落在 `seed_builtin_templates`。
- 未验证 / 未落地：旧版侧的对称并发写门（5 行，改 `quire-desktop`）等用户点头；`--import-library` 的断点续跑与冲突清单未做；真实共用库上的一轮已在 2026-11-06 夜间跑完（见下面「真实库切换实跑」），但合并后的长期往返（用户在两版之间来回写几天）还没开始。
- 验收：本轮新增/改写 6 道门（导入只增不删、organizer 两边都在、自导入与缺失源拒绝、`-shm` 探针、默认库路径、模板按预设播种），源码变异 M1-M6 逐条先跑逐字节相同的控制副本再改一处，红在预期用例名上（M1 UNIQUE、M2 organizer 计数、M3 自导入、M4 探针恒过、M5 默认路径、M6 模板重复）。副本上的端到端实跑：旧版库 ← GPUI 库，页数 8→11、块 289→295、笔记 111→113、任务 15→17、模板行 114-118 未动；合并结果由本轮新构建的 `quire-slint.exe --db <副本> --dump-state` 读出 `pages=16`，即旧版读得懂 GPUI 写进去的东西。全量测试数字见 `docs/DELIVERY-STATUS.md` 0.1.20 条。
- 取证过程有一条副作用必须交代：为核对旧版库的行数，我用了 platform-tools 的 `sqlite3` 以只读方式查询**真实** `%APPDATA%\Quire\quire.db`。SQLite 的只读连接仍会把 WAL checkpoint 进主库并删掉 `-wal`/`-shm`（主库 3,325,952 B，`integrity_check` ok，289 块、145 条笔记行）。没有丢数据，但「只读查询不动 sidecar」这个默认预期是错的，以后对真实库做计数要先想到这一条。同样地，本轮的两份日期备份（`%LOCALAPPDATA%\QuireBackups\pre-share-2026-11-06\{slint,gpui}`）是在两版还开着的时候复制的，不满足 `docs/RELEASE-AND-ROLLBACK.md` 第 14 行的静默要求；真实切换用的是重做的静默份 `pre-share-2026-11-06-quiet`，那两份早期副本只作为本轮实验的起点留档。
- 真实库切换实跑（2026-11-06 23:20-23:31，装机版 0.1.20）：前置是 `tasklist` 里没有任何 Quire 进程，静默备份 `pre-share-2026-11-06-quiet\{slint,gpui}` 与被复制的真实库逐字节相同（旧版主库 3,325,952 B `6a361d1769e139a9…`；GPUI 主库 `da63a52bdf62b3fc…` + `-wal` 1,458,512 B `eecbbcc57b7605c7…`），并核过备份里那颗 `-wal` 没有未落盘的帧——同一副本「db+wal」与「只有 db」两种读法都是 13 页 / 289 块 / 145 笔记行。合并前读数：GPUI Session 口径 8 正文页 + 5 条模板行（id 114-118，旧版用它自己的 `builtin-templates-seeded` 早已播好）+ 289 块 + 111 条在用笔记，旧版 `--dump-state` 同一颗库报 `pages=13`（含模板的原始行数，两个口径都对得上）；GPUI 试验库 8 页 / 54 块 / 2 笔记。装机：`Quire-GPUI-0.1.20-windows-x64-setup.exe` 7,860,330 B `39e8de79f0b109ad…` 静默装完，`%LOCALAPPDATA%\Programs\Quire GPUI\quire-gpui.exe` 26,581,504 B、`FileVersion 0.1.20.0`、sha256 `639E97A2BAC09AFA…` 与 `target/release` 那颗逐字节相同，HKCU 卸载项 `version=0.1.20`。合并：`quire-gpui.exe --import-library %LOCALAPPDATA%\QuireGPUI\quire.db`（不带 `--db`，目标即默认共用库）exit 0，JSON 报 pages 8→11、blocks 289→295、notes 111→113、tasks 15→17、attachments 0→0，`imported_pages` 是三条「未命名」，在共用库落成 id 1、7、8。合并后：`pragma integrity_check` = ok，pages 表 16 行 = 11 正文 + 5 模板，模板行 id 与合并前完全相同（真实库上确认了「播种按预设逐个问」没有摆出第二份模板），本次写进共用库设置表的唯一非合并键是 `gpui.templates-seeded-v1=true`；旧版 `--dump-state` 同一颗库改报 `pages=16`，与合并前那句是同一条打印，+3 正好是导入的三页。并发写门实拍：旧版实例（pid 113032）持着 `-shm` 时启动装机版 GPUI，GPUI 不开主窗口，弹模态框，标题「Quire GPUI — 无法启动」，正文原句「旧版 Quire 桌面端正打开着这个库：%APPDATA%\Quire\quire.db（另一个程序正在使用此文件，进程无法访问。 (os error 32)）两个版本不能同时写一套数据，先退出另一个再打开。」（框里那条绝对路径按本仓库惯例写成 `%APPDATA%` 形式，不落本机用户名）。旧版接 `--quit` 优雅退出后 GPUI 正常打开。
- 终态与回退点：GPUI 0.1.20 常驻共用库（窗口标题 `quire-gpui-0.1.20`，真实 3.3MB 库上 30 秒空闲 WS 122MB / Private 99MB / 387 句柄 / 41 线程——这是用户实际数据上的第一个数，与隔离种子库的基线不同口径）；旧版的滚动备份 `bak1/bak2/bak3` 已由合并后的库重新生成，合并前五份快照改名为 `quire.db.bakN.premerge-20261106` 原地留着；`%LOCALAPPDATA%\QuireGPUI\` 整目录未删也未动，它就是 GPUI 侧的合并前快照。回退按 `docs/RELEASE-AND-ROLLBACK.md`：退出 GPUI → 用静默备份整目录还原 → 开旧版。

## 跨端整理区断言改用唯一 ID（2026-11-06）

- 旧行为：`tests/sync_loopback.rs` 的双节点回环门在 A、B 各自建笔记/任务，交换快照后用**发起方的整型 id**去断言接收方那一侧的行存在（`b.organizer.note(note_a)`、`a.organizer.task(task_b)`）。它一直是绿的，绿的原因是运气：接收方那条 collections 的水位是 0，`merge_organizer` 给来行的"本机新 id"恰好落在 1，与发起方的 id 相同。
- 新行为：跨端断言先按 uuid 把行找出来、再用**该设备自己的** id 说话（新增 `note_id_by_uuid` / `task_id_by_uuid`，`tests/sync_loopback.rs:14`、`:24`），并加一条"一个 uuid 在这台设备上只有一行"的计数断言与一条 uuid 回读。B 侧后续的编辑与重开读回全部改用 `note_on_b`。
- 理由：这不是迁就实现，是回读规格的结果。`quire-desktop/docs/SPEC.md` §四十一写得明白：organizer 的 notes/tasks 按 **唯一 ID** 合并，「插入时给一个本机的**新** id」，而 core `Note::uuid` 的文档注释直接说 `id` 是「a per-device watermark a merge may renumber... not a name a device can hand to another one」。也就是说旧断言测的是规格禁止的东西。引入分配器 floor（上一条竖切）之后，来行 id 不再是发起方 id，这条一直潜伏的错法第一次照出来——红的是门，不是产品。
- 验收：`cargo test --test sync_loopback` 绿；控制副本（逐字节相同）绿；变异 M7（`sync_organizer_changes` 不再为到达的笔记发 `NoteAdded`）红在 `tests\sync_loopback.rs:323`「A's note did not arrive on B」，变异 M8（同样对任务不发 `TaskAdded`）红在 `:379`「B's task did not arrive on A」。两条都先跑过控制，且 M7 的红证明新断言比原来那句 `assert!(...is_some())` 更会说话：旧的标题级断言（`merged_b.notes` 里有没有这条笔记）在两个变异下仍然是绿的，因为它读的是 merge 的**输出**而不是这台设备**落了**什么。

## 侧栏折叠门的点击断言补上几何取证（2026-11-06）

- 现象（一条仍未定位的红，按失败记录留档）：`view::view_tests::collapsing_a_sidebar_group_takes_its_rows_out_of_the_layout` 在全量 `cargo test --locked -j 8` 里红过一次，报 `the click landing on the reported row bounds must open that page`，`left: PageId(8) / right: PageId(7)`——点收藏行打开的是下面那行。同一条红在 0.1.18 那轮也出现过一次（本文件上一条竖切的"测量诚实性"记的正是它），两次都不复现。
- 已排除的两个嫌疑：① 单独串行连跑 3 次、bin 套件并行连跑 5 次、release 串行全量 1 次，共 9 次全绿；② 按上一条的猜测把 TCP+UDP 5878 用另一个进程占住（测试日志里那句 `os error 10048` 就是它），再连跑 6 次仍全绿——同步端口占用与该红无关，上一条竖切写下的这条嫌疑**被本轮实测否掉**。
- 本轮改动：给该门补两处取证，不改它的任何断言方向。① 点击前重新读一次该行的 bounds，若与首次读到的 `origin.x/origin.y/height` 不一致，就报"树在两次快照之间动了"而不是把责任推给命中区；② 最终那条 `assert_eq!` 的失败信息现在把 `favorite-nav-*` / `recent-nav-*` / 两个分组头 / `workspace-root-drop-target` 各自的 `(y, x, height)` 全部打出来，并打出实际点击点。下一次再红，报的就是机制而不是症状。
- 变异自证：C1 控制副本（逐字节相同）绿；M9 把该行的 `on_click` 改成打开 `PageId(0)` 后，门红在预期的最终断言上，新信息当场打出 `favorite-nav-7 Some((156.0, 8.0, 28.0))`、`sidebar-recents-toggle Some((184.0, 8.0, 24.0))`、点击点 `(28.0, 170.0)`——即 170 确实落在 156..184 那一条里，失败信息与行位置对得上。
- 未证的一条，明说：新增的"bounds 前后一致"那句是夹具完整性检查，不是行为门——本轮构造不出能让它单独红的单点源码变异（两次读之间没有任何事件），所以它只在未来真的出现"树动了"时提供分辨力。该门的原始红仍未定位，不当作已解决。

## 同步入站快照里的模板页在本端丢弃（2026-11-08）

- 旧行为（0.1.20 及以前）：`sync_apply_remote` 原样接受对端快照。GPUI 自己的 `sync_export` 不导出模板页、`replace_all` 再把本机 5 条种子挂上（`src/session.rs:3796`）；Android 的导出则把设备自己的 5 条种子模板也发出来（`quire-compose/rust/src/sync.rs:1258`）。于是每次合并都拿远端模板去撞本机同 id 种子，批量写入报 `storage sql error: UNIQUE constraint failed: pages.id`，同步永久失败。
- 新行为：入站时先按 `page.template` 收集 id，把模板页、挂在模板页下的块、以及父引用指向模板的页面一并从远端快照里剔掉（`src/session.rs:3958-3980`），再做三方合并。模板仍由 `replace_all` 用本机种子重建。
- 理由：模板是每台设备自己的出厂种子，不是用户内容；两端对“模板是否进快照”的约定本来就不一致，合并层不该为这个差异造第二套模板。手机端没有模板选择器（`workspace.rs` 跳过模板页），丢弃不会造成用户可见的数据损失。
- 附带修复：shadow 判定页面已删除时，合并结果里该页的块此前会留下（core 的页/块合并互不级联），现在按存活页集合过滤块（`src/session.rs:4178-4182`）。
- 已知副作用：手机自己的 5 条空种子模板会在它自己的 `replace_all` 换代时消失（手机看不到模板，无用户可见影响）；GPUI 侧 5 条模板不受影响。

## 匿名 0xC0000409 崩溃：panic 落盘（2026-11-30，0.1.29）

- 旧行为：release 是 `#![windows_subsystem = "windows"]`，没有控制台。两次真实崩溃（11-19 0.1.27 debug、11-29 0.1.28 workshop release，均在运行约 20 小时后）在事件日志里只剩 `ucrtbase.dll` + `0xC0000409` + `P9=7`，即 Rust panic 从 Win32 消息回调的 `extern "system"` 边界逃出后直接 fast-fail；WER 归档里只有 `Report.wer`，没有可读的 panic 消息，无法归因到具体代码行。用户回忆的触发面是「点笔记 / 整理区」，但记不清具体动作，场景重建不出来。
- 新行为：启动时安装链式 panic hook，保留默认输出的同时把 payload、源码位置与强制 backtrace 追加到 `%LOCALAPPDATA%\QuireGPUI\panic-report.txt`（无 `LOCALAPPDATA` 时退到 temp）；单文件写、保留最近 120 行，下一次崩溃的条目在最前。整理区右键菜单的键盘处理里两处 `expect`（`next_menu_selection(...)` 与 `organizer_context_menu`）改成 `if let`，避免陈旧事件把一次可恢复的失配变成进程级 abort。
- 理由：这不是把崩溃「修好了」——触发路径还没定位。但旧状态下每次闪退都只产出一个匿名 WER bucket，无法区分是视图代码、GPUI vendor 还是注入模块；先把可观测性补上，下一次再崩就能直接读文件名和行号。把菜单里的两处 `expect` 去掉则是零成本的防御：它们所在的回调同样在 Win32 消息路径上，panic 的代价是整个进程。
- 验收：新增 `panic_logger_tests::a_panic_is_written_before_the_process_dies`（临时目录里真触发一次 `catch_unwind` panic，断言落盘文件含 payload、位置和时间戳）与 `view_tests::clicking_a_long_multiline_note_card_does_not_panic`（长中文多行笔记卡渲染并单击进详情，排除 0.1.27 的文字改动是这轮触发点）；`cargo fmt` 后 `cargo check --locked --bin quire-gpui --tests` 通过。未部署、未替换用户正在运行的实例、未读写真实用户库。

## 速记小窗的黑底黑字与无声发送（2026-12-03，0.1.30）

- 旧行为：速记小窗（Alt+N / 托盘「新建速记」）的输入框从未设置 `TextInput.text_color`。GPUI 在布局阶段按 `TextStyle` 的默认黑色塑形，而窗口背景是当前主题（midnight）的近黑渐变，于是输入文字、占位提示和字数行几乎与底色同色。保存按钮同帧 `remove_window()`，唯一的「已发送」反馈落在主窗口右下角；用 Alt+N 唤出速记时主窗口通常缩在托盘里，用户点完保存看不到任何回执。
- 新行为：小窗创建时即把主题的 `fg` 写给输入框（`QuickNoteWindow::new`），主题切换仍由 `apply_palette` 同步；保存成功后小窗停留 900ms，右下角显示与主窗同款绿色「已发送 / 笔记已保存到列表」小票再自动关闭。停留期间 Esc/× 只关窗、不再把已写入的草稿缓存成待发（否则下次重开再提交会重复建笔记），重复提交也被 `submitted` 忽略。顺带把速记浮层（笔记区 ＋ 打开的捕获卡）补进 `apply_palette` 的输入色列表，运行时切主题不再留下旧主题的墨色。
- 理由：速记是全局热键入口，反馈必须出现在用户正看着的那个窗口里；把回执交给一个可能被托盘藏起来的主窗，等于没有反馈。输入墨色显式赋值则是从根上避开 GPUI 的黑色默认值，而不是让每个新输入控件再踩一次。
- 验收：新增 `view_tests::quick_note_popup_colours_its_field_and_holds_a_receipt`（打开小窗后断言输入框 `text_color` 非空；提交后断言 `submitted`、无待发缓存、笔记已落库）；`cargo check` 与该测试通过。未启动用户实例、未替换正在运行的 0.1.29。

## 任务栏窗口按钮没有 Quire 图标（2026-12-04，0.1.31）

- 旧行为：GPUI 建窗时只设了标题与透明标题栏，从不告诉 Windows 这个窗口长什么样（vendored gpui 0.2.2 的 `platform/windows/window.rs` 里没有任何 `WM_SETICON` / `class.icon` 的赋值，`class.icon` 一直是 0）。于是任务栏上的窗口按钮画的是系统通用占位图（灰白窗口图标），Alt+Tab 里也是同一个占位图。应用**有**图标：`assets/quire.ico`（30,733 B，7 张 PNG-in-ico：16/24/32/48/64/128/256，32bpp）由 `build.rs` 以 `IDI_MAIN`（101）嵌进 exe，托盘图标读的就是它——实测用 `LoadLibraryExW(LOAD_LIBRARY_AS_DATAFILE)` 探测，exe 内的 IDI_MAIN 在 default/32/16/48 四种尺寸都能加载成功。缺的只是把它交给任务栏按钮。
- 新行为：新增 `platform::set_window_icon(window)`（`src/platform/mod.rs`），用 `GetModuleHandleW` + `LoadImageW(IDI_MAIN, LR_SHARED, SM_CXICON/SM_CXSMICON)` 取大/小两个尺寸，再 `SendMessageW(WM_SETICON, ICON_BIG/ICON_SMALL)` 交给主窗口；`src/main.rs` 在窗口创建后的第一次 `window.update` 里调用。图标按系统自己的尺寸取（100% 是 32×32，150% 是 48×48），`.ico` 里 7 个尺寸齐全，缩放不会糊。
- 理由：托盘图标一直是对的（`NIM_ADD` 成功，Windows 11 只是把它折进了「显示隐藏的图标」溢出区），唯独任务栏按钮画着别家应用的占位图——那是用户找这个应用时最先看的一格。资源早就在 exe 里，缺的是一句 `WM_SETICON`，补它不引入任何新资产。
- 验收：`cargo build --release` 通过；0.1.30 产物截图确认任务栏按钮此前是系统占位图（`shot-btn2.png`），修复后由用户重启 0.1.31 确认。本轮未启动或替换正在运行的 0.1.30 实例，所以没有修复后的运行截图。托盘图标本身仍在 Win11 溢出区，**本轮没有**改动通知区可见性（那是另一件事）。

## 删页不再问「要不要删」（2026-12-04，0.1.31）

- 旧行为：旧版 Slint 在删页前弹确认框「删除页面？」/「删除「{title}」及其所有子页面？」，两个按钮（删除页面树 / 取消）。GPUI 端复刻了这个框：侧栏上盖一块浮层，`confirm_delete_page` 状态、浮层渲染与侧栏挂载点各一份。后果是：一次**不可撤销**的写要靠弹框来兜底——core 收到 `Change::PageDeleted` 后连同该页正文块一起 drop，没有恢复 API，也没有历史条目；而同一个应用里，整理区的笔记/任务删除早就走「先删 + 撤销浮条」（旧版 ADR-0108），页面却走弹框，同一个应用两套规矩。
- 新行为：删页直接删，不问。页面连同子树**立刻**从目录树上消失，右下角弹一张绿色小票「已删除「{title}」/ Ctrl+Z 可撤销」。真正的 `deletePage` 命令**延后**到 4 秒窗口结束才发出（`TOAST_WINDOW_MS`，与 toast 存活时间同长）；期间按 Ctrl+Z，命令**从未发出**，页面因此「从来没被删过」。第二个删除请求会把前一个还在等待的删除变成真的。「至少保留一个页面」的护栏保留，且在发小票**之前**就检查。旧版的确认浮层整套删除：`confirm_delete_page` 状态、`cancel_delete_page`、浮层渲染与侧栏挂载点。决定与理由见 `docs/ADR-003-PAGE-DELETE-UNDO.md`。
- 理由：用户 2026-12-04 明确要求桌面端跟上整理区的规矩。撤销只能落在键盘上（桌面端 toast 是被动浮条，没有可点动作），文案沿用桌面端既有词汇「Ctrl+Z 可撤销」。窗口长度必须等于小票寿命——票还在但 Ctrl+Z 已经不管用，票就在撒谎。
- 已知代价（core 的能力边界，不是本次取舍）：**窗口过去之后删页不可撤销**。core 没有恢复删页的 API（`Change::PageDeleted` 只带 id，块已 drop），要做真撤销得先给 core 补恢复语义。窗口内退出应用，页面还在。
- 验收：新增 `view_tests::deleting_a_page_takes_its_row_away_and_waits_out_the_undo_window`（行立刻消失、会话里还没写、窗口结束后才真删、小票同退）与 `view_tests::ctrl_z_brings_back_a_page_that_is_waiting_to_be_deleted`（撤销后行回来、读者回到那一页、小票消失）；`cargo test --locked` 除既有 `sync_merge_applies_remote_organizer_changes_and_persists_shadow` 遗留失败（本次改动前的干净树上同样复现，与删页无关）外 67 项全绿。未读写真实用户库（验收走 `%TEMP%` 副本）。

## 跨行/跨块选区与可发现的撤销（2026-12-08，0.1.34）

- 旧行为：一个文档块是一个独立 `TextInput`，鼠标拖选只能留在起始块；拖到第二块时第一块的输入框收不到 `MouseMove`，第二块又不知道按钮已按下，于是第二行的第一个字进不了选区，拖动也永远停在第一块（两行以内）。同一块内软换行时，GPUI 的 `position_for_index` 把换行边界字节报成**上一行行尾**（`x=宽, y=上一行`），光标和选区高亮都画在上一行末尾，第二行首字看起来没选中。撤销/重做只有 Ctrl+Z 键位，顶栏和命令面板都没有入口。
- 新行为：`TextLayout::position` 把软换行边界字节放回下一行行首（`x=0, y=下一行`），光标与逐字素选区高亮都跟着修正。文档层新增跨块选区：`Workspace` 用 `DocumentPoint { block, byte }` 记录 anchor/head；拖过块边界后由根节点的鼠标移动按悬停行继续推进；`Shift+↑/↓` 到块边、`Shift+←/→` 到块边、`Shift+Home/End`、`Shift+点击` 都从上一个光标/选区锚点扩展。参与块各自画自己的一段选区，非焦点块也能画（`document_selection` 让绘制不再要求焦点）。`Ctrl+C/X`、`Backspace/Delete`、`Enter`、直接输入、粘贴、`Esc` 都对整段范围生效；`Ctrl+A` 在已有跨块选区时扩到整页（单块内仍按旧版只选当前块）。删除/替换由 `Session::replace_document_range` 一次写成一条历史：首块前缀与末块后缀合并，中间块整体移除，`Change::BlockTextSet` + 各 `Change::BlockDeleted` 共用一条 undo；再按一次 Ctrl+Z 同时恢复所有块。顶栏新增 `↶`/`↷` 按钮，命令面板新增「撤销 / 重做」两项，和键盘走同一套 `undo`/`redo`。
- 理由：用户 2026-12-08 反馈“第二行第一个字选不出来、只能选两行”且“文档里没有撤销”。选区与撤销都是文档编辑的基础能力，不是新页面；按钮是为了让只用鼠标的用户也能发现历史，命令面板则给不想记快捷键的用户一个入口。跨块删除保持“一次用户动作 = 一条 undo”，否则按一次 Delete 要按多次 Ctrl+Z 才能回到原文。
- 跨块行内标记：`Session::toggle_marks_range` 按块对选中的每一段分别规划 `ToggleMark`，所有块共用一条历史，因此 `Ctrl+B/I/E/Shift+X/M` 在跨块选区上会一次作用全部块、一次 Ctrl+Z 全部恢复；再按一次同一快捷键则逐块反转。`Ctrl+L` 链接仍只取焦点块的一段（链接编辑器还没有多块语义）。
- 已知边界：跨块 `Enter` 的“删选区 + 拆块”仍是两条历史（删除一条、拆分一条）；但拆分本身已改走普通 Enter 路径，焦点落在新拆出的后半块（此前焦点错误地留在左半块）。拖选到视口外不会自动滚动；跨块 `Ctrl+L` 链接仍单块。真实鼠标拖选/中文 IME 仍需桌面端人工验收。
- 验收：`input::input_tests::wrapped_rows_put_their_first_grapheme_on_their_own_row`（每个软换行边界的位置必须是下一行 `x=0`）、`dragging_down_a_wrapped_block_selects_every_row`（同一块拖到底选全段）；`view_tests::dragging_across_two_blocks_creates_a_document_selection`、`dragging_up_across_blocks_selects_the_earlier_block`（真实鼠标拖过块边界，上下两个方向都从块首开始）、`typing_after_a_real_mouse_drag_replaces_the_selection`（真实拖选后直接输入，整段被替换、一次 undo 恢复）、`shift_down_from_a_block_edge_extends_the_selection_into_the_next_block`（连按两次到第三块）、`shift_right_at_a_block_edge_selects_into_the_next_block`、`shift_click_across_blocks_extends_from_the_last_caret`、`ctrl_a_grows_a_cross_block_selection_to_the_whole_page`、`copy_and_cut_take_the_whole_cross_block_selection`、`backspace_over_a_cross_block_selection_deletes_the_whole_range`、`typing_over_a_cross_block_selection_replaces_the_whole_range`（均断言一次 undo 恢复两块）、`bolding_a_cross_block_selection_marks_every_slice_as_one_undo_step`（两块各得一段 Bold，一次 undo 全清）、`enter_over_a_cross_block_selection_splits_the_surviving_block`（删选区后拆成前后两块，焦点与下一次输入都落在后半块）、`paste_over_a_cross_block_selection_replaces_the_range`、`ime_commit_over_a_cross_block_selection_replaces_the_range`（合成中→提交的中文串替换整段）、`ctrl_z_undoes_typing_that_happened_in_a_document_block`、`the_topbar_undo_and_redo_buttons_work_the_document_history`；`session::tests::replacing_a_cross_block_range_is_one_undo_step_and_reopens`（删除与插入各一条历史，flush 后重开库读回）。`cargo test --locked --bin quire-gpui` 135 项全绿；`cargo test --locked --lib` 的 68 项通过、仅既有的 `sync_merge_applies_remote_organizer_changes_and_persists_shadow` 失败（与本轮无关，干净树上同样复现）。未启动用户实例、未读写真实用户库。
- 追加修复（同日反馈“鼠标移过去加号/选项就看不到”）：块行自身的 hover 命中区止于文字左缘，而 `+`/`⋮⋮` 的 gutter 在 `left(-42px)` 处；指针从文字移向按钮时会先收到 row leave，`document_hover` 归空并启动 120ms 淡出，指针到达时 chrome 已经没了。新增 `document_rail_hover` 作为第二个持有者：gutter 自己的 `on_hover` 接管指针，row 与 rail 任一持有都保持挂载；进入 gutter 会取消同块的待淡出计时器，只有两者都离开才启动淡出。gutter 的 hover 条改成整行高度并上对齐按钮，所以从软换行第二行移向左边的按钮也不会漏掉。验收：`view_tests::the_rail_holds_on_when_the_pointer_moves_into_the_gutter`、`a_wrapped_rows_rail_holds_from_the_lower_lines_too`（后者在 600+ 字节长段落的最后一行离开文字、进入 gutter，越过淡出窗口后按钮仍在），原有 6 项 rail 测试（含“淡出副本不吞点击”）继续全绿。
- 追加修复（同日继续）：块的 `TextInput` 只覆盖塑形文字，行 4px 上下 padding 和前缀区不属于输入控件，点那里此前不落光标（下一笔输入会落到旧焦点块）。行本身补 `on_mouse_down(Left)`：命中在输入 bounds 内则让输入自己处理，在 padding/前缀里则用 `index_at` 落 caret（下方点=块尾）；Shift+click padding 也扩展选区。另：`Shift+←/→` 在已有块内选区、且移动端已到块边时此前会静默停住，现在会继续跨块。验收：`clicking_the_row_padding_outside_the_text_still_focuses_the_block`、`shift_clicking_the_row_padding_extends_the_selection`、`shift_right_crosses_the_edge_even_after_selecting_within_the_block`。
- 追加修复（同日继续）：Markdown 多块粘贴在 UI 上从未生效。`editor_rich_paste_key_down` 挂在根节点的 `capture_key_down`，但 GPUI 的 action 分发在 bubble 阶段默认把 `propagate_event` 置 false，绑定了 `ctrl-v` 的 `TextInput::paste` 一执行，根节点的 key-down 监听就根本没跑；剪贴板里的 `**粗体**`、`- [x]`、代码围栏被原样塞进一个段落。现在由 `TextInput::paste` 自己识别：结构文本发 `InputEvent::PasteDocument`，workspace 走 `Session::paste_block_structure` 落成块森林并一条 undo；图片条目发 `InputEvent::PasteImage`，workspace 走 `import_clipboard_image`；普通文本仍由输入框本地粘贴。该识别用 `TextInput.document_input` 门控：页面标题/查找/设置等普通字段即使粘到 `- [x]` 这种 Markdown 也按字面文本粘，不会往正文里插块。旧根监听与旧方法已删除，避免未来两条路径重复插入。验收：`pasting_markdown_structure_creates_blocks_in_the_document`（Todo/Code 块出现、围栏不再进正文）、`plain_text_paste_still_lands_in_the_focused_block`（普通文本与一次 Ctrl+Z 恢复）、`markdown_looking_text_in_the_page_title_is_pasted_literally`（标题仍是文本、块的数目不变）。图片粘贴路径未做自动化测试（需要真实剪贴板图片）。

## 笔记工具条去掉「复制全部」、多选开关并入批量行（2026-12-08）

- 旧行为：笔记页工具条从左到右是「复制全部 / 指令… / 最新创建 ⌄ / 多选」；进入多选后，`已选 N 项`、`全选`、`复制`、`删除`（回收站里是 `恢复所选`）另起一行，`取消多选` 仍留在上面那行。用户 2026-12-08 要求去掉「复制全部」这个按钮，并让「多选」和「复制」「取消多选」那几个位置靠近。
- 新行为：工具条删掉「复制全部」（连 `copy_all_visible_notes` 一并删除，批量复制继续走多选里的「复制」，其导出文本改由 `organizer_notes_copy_payload` 生成，跳过评论和空条目）。未进入多选时工具条仍是「指令… / 最新创建 ⌄ / 多选」；进入后这一行换成「已选 N 项 / 全选 / 复制 / 删除（或恢复所选）/ 取消多选」，不再单起一行。为了这一行不被两套动词挤满，多选期间暂时隐藏「指令…」和排序，退出后恢复。
- 理由：两行各管一半批量语义，用户要来回找按钮；旧版 Slint 参考的多选态就是用一个动作行替换普通工具条（`OrganizerArea.slint` 的 selecting 分支只有 已选/全选/复制/完成/删除/x）。「复制全部」的语义仍由多选 + 全选 + 复制覆盖。
- 验收：`view_tests::the_note_selection_verbs_and_their_toggle_share_one_row`——打开笔记页、选中一条后读实窗几何：`organizer-note-copy-all` 不存在，`全选`、`复制`、`多选开关` 三者的 y 坐标相同（±1px）且从左到右依次排列。`cargo fmt --all -- --check`、`cargo check --all-targets --locked` 与 `cargo test --locked --bin quire-gpui` 136 项全绿。未启动用户实例、未读写真实用户库；真人鼠标点击仍待用户在场验收。任务页工具条未改。

## 速记发送后只留主窗口一张小票（2026-12-19，0.1.37）

- 旧行为：0.1.30 先在速记小窗里停 900ms 画小票；之后改成提交即销毁数据窗口，并在同一位置另开一个透明小票窗口（`QuickNoteToast`），同时 `save_quick_note` 仍会给主窗口弹一张同文案的「已发送 / 笔记已保存到列表」。两处同时出现时，一张压在速记窗口旧址上、一张在主窗口右下角，位置相近就会叠在一起。用户 2026-12-19 反馈“速记窗口里面还是显示已发送，跟窗口外的 toast 重合”。
- 新行为：速记提交成功后立即销毁数据窗口，不再另开锚定小票窗口；一次保存只有主窗口右下角那一张 workspace toast。`QuickNoteToast` 组件、`open_quick_note_toast`、`quick_note_toast` 字段与全部 `QUICK_NOTE_*` 常量一并删除，避免留下只会在旧路径复活的分支。
- 理由：用户明确要求去掉速记窗口里的那张小票；同一次保存给两处回执既重复又互相遮挡。回执继续走全局同一个 `show_toast`，文案和停留时长与其它操作一致。
- 已知代价：主窗口缩在托盘时，这张 toast 看不见（状态栏 `速记已保存` 仍会更新，下次显示主窗可见）。这是本轮按用户要求取舍的结果，不再用第二个窗口补回执。
- 验收：`view_tests::quick_note_popup_colours_its_field_and_leaves_one_workspace_receipt`（提交后数据窗销毁、无待发草稿、`toast_message`/`toast_detail` 恰好是「已发送 / 笔记已保存到列表」这一张、笔记已落库）；`cargo test --locked --bin quire-gpui` 136 项全绿；`cargo test --locked --lib` 68 项通过、仍只有既有的 `sync_merge_applies_remote_organizer_changes_and_persists_shadow` 失败（与本轮无关，干净树上同样复现）。未启动 GUI、未读写真实用户库；真实窗口里的叠放消失仍需用户桌面确认。

## 页面顶栏去掉撤销/重做箭头（2026-12-19）

- 旧行为：0.1.34 为让鼠标用户也能撤销，在文档顶栏加了 `↶`（撤销，左转箭头）和 `↷`（重做，右转箭头）两个按钮。0.1.36 把它们从窗口标题栏移到页面顶行面包屑右侧，但仍旧可见。用户随后明确要求“标题栏中不应该有左箭头和右转那个符号”，并指出上一轮只是挪位置、没有去掉。
- 新行为：页面顶行的 `↶`/`↷` 两个按钮一并删除，`page-undo`/`page-redo` 的 id、selector 与调试锚点全部移除；面包屑行现在只有面包屑本身。撤销/重做仍走 `Ctrl+Z` / `Ctrl+Shift+Z` 和 Ctrl+K 命令面板的「撤销 / 重做」，文档历史与快捷键绑定一字未改。
- 理由：用户要的是这两个箭头从界面消失，不是从标题栏搬到页面顶行；保留键盘与命令面板入口，鼠标用户仍有 discoverable 的发现路径，不必用一个用户明确拒绝的图标来承担。
- 验收：`view_tests::the_page_top_row_has_no_undo_redo_arrows`——真实窗口读 `page-undo`/`page-redo`/`topbar-undo`/`topbar-redo` 四个 selector 均不存在，并键入 `x` 后按 `Ctrl+Z` 断言正文回到原文，证明去掉图标没有连带砍掉撤销能力。未启动 GUI、未读写真实用户库；真实窗口观感待用户桌面确认。

## 设置页与笔记滚动不再每帧重算整页（2026-12-20，0.1.41）

- 旧行为：`Workspace::render` 每帧无条件构建组织器两个标签页的全部内容：笔记列表用 `.children(note_rows)` 给每一条笔记建卡，任务页的任务行/看板列也照样构建；即使正在文档页或设置页，这些树也都先建出来再用不上。另有多处每帧成本：`Palette::load` 每次调用重新 `serde_json` 解析 `palettes.json`；每帧对每篇笔记做两次 `search_query.to_lowercase()`；每帧做一次 `reference_count` SQL；命令面板的页面/块扫描和设置页的 MCP/同步日志 JSON 解析在覆盖层关闭时也照跑；`visible_document_blocks` 每帧遍历全部块与祖先链。最重的一处是 `Palette::load("system")`：它每次都启动 `reg.exe` 查询 `AppsUseLightTheme`，本机实测单次 438ms；设置页的 `theme_options` 每帧都会调用它，于是打开设置和切换 tab 的每一帧都停半秒以上，表现为“点开就卡住、切 tab 特别慢”。
- 新行为：笔记列表改为 `ListState` 虚拟列表（只构建视口及 overdraw 范围内的卡；过滤/排序变化时重置测量，编辑中的笔记单独 `splice` 重测）；组织器内容按 `organizer_open` 与当前标签页门控，关闭或不在该页时不再构建另一页/整页 DOM；`Palette::load` 的 JSON 解析结果用 `OnceLock` 缓存；系统主题结果缓存到 `SYSTEM_PALETTE_ID`，由 `Workspace::new` 的 `window.appearance()` 和已有的 appearance 变更订阅更新；渲染路径不再启动任何外部进程。另：笔记/任务搜索词每次渲染只转小写一次；设置页搜索不再顺带过滤背后的笔记；`backlinks_count` 仅在文档页查询；命令面板数据仅在其打开时扫描；MCP/同步日志仅在设置页打开时解析；文档块遍历仅在文档页执行。
- 理由：用户 2026-12-19 反馈“点开设置页面很卡、笔记页面滚动不顺畅”，0.1.40 的 DOM/扫描优化后 2026-12-20 仍反馈“点开设置界面就卡住，切换 tab 响应特别慢”。临时帧耗时探针复现：设置页打开 4.38s、各 tab 1.2–3.1s；去掉每帧的 `reg.exe` 后同一探针为打开 25ms、tab 21–25ms（都在 debug 测试构建里，release 更快）。根因不是 GPU，是每帧做 O(全部笔记/任务/块) 的建树/克隆/解析，外加一次进程启动。
- 验收：新增 `view_tests::organizer_notes_list_only_lays_out_the_rows_near_the_viewport`——200 条笔记时首屏只布局 <60 张卡，滚到第 150 条后只新增视口附近的卡、总数仍 <100，证明没有退回全量建卡；`cargo test --locked --bin quire-gpui` 137 项全绿；`cargo check --locked --all-targets`、`cargo fmt --check` 通过；Release 构建与隔离 smoke（500 blocks + 速记/托盘/MCP）通过。未在用户真实库上跑；真实窗口的卡顿是否消失仍需用户用 0.1.41 确认。

## 设置从弹窗改为窗口内整页（2026-12-20，0.1.42）

- 旧行为：设置是 `settings-overlay` 模态层：全窗半透明黑底，中间一张 560×612 的圆角卡片，卡片自己滚动，点卡片外关闭；打开时背后的页面仍然完整渲染。
- 新行为：沿用同一套标题、搜索框、六个 tab 和分节内容，但改为 `page_content` 里的整页 `settings-page`：占满主窗内容区、跟随窗口尺寸，页面自身滚动；不再有遮罩、居中固定卡片、圆角/阴影，也没有“点外面关闭”。侧栏保留，打开设置时「设置」行高亮、笔记/任务行不再高亮；再次点侧栏设置或 Esc 关闭并回到之前的页面/焦点。设置页打开期间不再构建笔记/任务/文档页内容，之前的按页门控继续生效。
- 理由：用户 2026-12-20 明确要求“设置界面不要用弹窗的形式，而是复用它这个页面内的，也做到窗口内占满的设置页”。弹窗形式在设置内容变多时只能挤在 560px 里滚动，和主界面的页面导航也不是同一套空间模型。
- 验收：`view_tests::settings_opens_as_a_full_page_instead_of_a_dialog`——1200×800 窗口打开设置后 `settings-page` 宽高均大于 600px、右缘不超出视口，`settings-overlay`/`settings-dialog` selector 均不存在，搜索框存在且持有焦点，关闭后 `settings-page` 消失、`theme_picker_open` 为 false；`cargo test --locked --bin quire-gpui` 138 项全绿；`cargo check --locked --all-targets`、`cargo fmt --check` 通过。0.1.42 Release 构建、`PerMonitorV2` manifest 与隔离 smoke 通过；已在用户真实库上启动 0.1.42，用自动化点击侧栏「设置」并截图确认整页铺满内容区、侧栏保留、主题卡与「完成」按钮正常显示。用户人工手感仍待确认。

## 速记发送回执回到速记窗内（2026-12-29，0.1.51）

- 旧行为：0.1.37 为消除“速记窗内与主窗右下角两张小票重叠”，删掉了速记窗内小票，只保留主窗口的 workspace toast。但速记通常由 Alt+N 唤出，此时主窗口藏在托盘里，workspace toast 根本不可见；提交后速记窗消失，用户看不到任何“已发送”。回归测试只断言 `Workspace::toast_message` 字段有值，不检查它所在的窗口是否可见，所以后续测试一直是绿的。
- 新行为：速记提交成功后，小窗自己停留 900ms 显示唯一的绿色“已发送 / 笔记已保存到列表”小票后自动关闭；`save_quick_note` 不再触发主窗口的 `show_toast`，避免再次出现两张回执。提交即释放 `quick_note_window` 句柄，停留期间 Alt+N 可立即开新速记；期间 Esc/× 不回写已保存草稿，重复提交被 `submitted` 忽略。
- 理由：回执必须出现在用户当前看着的速记窗里，而不是可能被托盘隐藏的主窗；只保留这一张也就不存在重叠。
- 验收：`view_tests::quick_note_popup_colours_its_field_and_holds_one_visible_receipt`（提交后小窗仍在并处于 submitted，主窗 toast 为空，笔记已落库，900ms 后小窗自动关闭）通过。未启动用户实例、未读写真实用户库。

## 任务区侧栏选中态与图标化操作栏（2027-01-02）

- 旧行为：点击“任务”后“任务”行没有高亮，页面树里的当前页（如“未命名”）仍保持高亮；任务/笔记工具栏的“搜索任务”“＋ 新建任务”“平铺”“＋清单”“多选”“排序：手动顺序”“批量操作指令…”等是带边框的文字 chip，批量条也全是文字按钮。
- 新行为：侧栏高亮只跟随当前内容区域（页面/笔记/任务/设置），整理区打开时页面树和收藏行不再高亮，设置页覆盖时仅“设置”亮；上述操作统一为 28×28 图标按钮，文字保留在悬停 tooltip，动态值（排序方式、全选/取消全选、多选/取消多选）同步更新；“已选 N 项”仍以状态文本显示。笔记标签页的对应工具栏和批量条、看板列“添加任务”、回收站行的恢复/彻底删除也一并统一。
- 理由：用户 2027-01-02 反馈“选中任务但侧栏高亮还在文档那边”以及“按钮不应该显示文字，比如排序、手动排序、批量操作指令、新建任务等，很没设计感”。旧实现把文档输入焦点误当成选中态来源，页面选中态也没有让位给整理区，造成高亮错位。
- 验收：`the_sidebar_selection_follows_the_visible_area_not_focus`（保留文档焦点打开任务仍高亮“任务”，切到笔记/设置/页面分别转移）与 `the_task_toolbar_actions_are_compact_icon_buttons`（标题栏动作均为 28×28）通过；笔记多选行、笔记/任务搜索、侧栏头部等 6 项定向回归通过；完整 bin 套件 157 过 / 6 失败，失败项仍是改动前已有的块拖选/导轨断言；隔离库 1280×800 深色真窗确认高亮切换、图标排布和 tooltip 显示。未发布、未提交、未 bump 版本。

## 多选笔记批量转为任务（2027-01-02）

- 旧行为：单条笔记的 ⋯ 菜单有“转为任务”，但进入多选后工具栏只有全选、复制和回收站，没有批量转换入口；单条转换也不是一步原子操作：先建任务、再改标签正文，最后延迟把笔记移入回收站，按一次撤销并不能同时退回两者。
- 新行为：非回收站的笔记多选工具栏新增 28×28 的 `todo-check` 图标按钮“将所选笔记转为任务”，与已有图标工具栏同一套 hover/tooltip 尺度。一次点击按当前可见顺序把所有选中笔记各建成一条收集箱任务：标题沿用单条转换的规则（空标题取正文第一行并最多 50 字），正文进入任务备注，标签原样保留；源笔记在同一 organizer batch 中移入回收站。该批任务创建 + 笔记移入回收站是一步 organizer undo：Ctrl+Z 一次恢复全部笔记并移除全部新任务，Ctrl+Y 重做；转换成功后切到任务页并选中第一条新任务。
- 理由：多选应当能对整组笔记做同一个动作，不能让用户逐条打开详情再转换；批量动作必须是原子的一步，否则误选后要按多次撤销，且可能留下“笔记恢复了但任务还在”的半转换状态。
- 验收：`session::tests::converting_notes_to_tasks_is_one_organizer_undo_step_and_persists` 断言两条笔记（含空标题、回退标题、正文与标签）一次转换、一次 undo/redo、flush 重开后任务与回收站状态一致；`view_tests::multi_selected_notes_convert_to_tasks_from_the_icon_toolbar` 从真实渲染的工具栏点击 28×28 图标，断言两条任务、两个源笔记入回收站、切到任务页并选中新任务。另核对 1581cbe 已包含上一轮图标化按钮改动，未部署的 0.1.81 才有旧文字按钮；本次随 0.1.82 部署。

## 行 hover 三点、文件管理器式多选与统一菜单（2027-01-02）

- 旧行为：页面树、收藏和最近三组行只有右键能打开页面菜单，鼠标移上去没有三点；笔记行根本没有行尾菜单，任务行虽有 `⋯` 却只是文字按钮；笔记和任务大多要求先按工具栏“多选”，Ctrl/Shift 没有文件管理器式语义；多选状态下右键会被当成切换单行的动作，笔记只出现“取消选中”，任务则直接拒绝打开菜单。各菜单宽度在 176–240pt 之间，行高 30pt、内边距 6pt、图标 16pt，页面菜单用固定 318pt 高度钳制；斜杠和 @ 菜单完全是另一套无卡片背景的 28pt 行。
- 新行为：页面树/收藏/最近行在鼠标悬停或当前页时显示 26×26 的 `more-horizontal` 按钮，按下就在光标处打开与行右键同一个页面菜单；笔记行新增同样的 ⋯，任务行的文字 ⋯ 换成同一图标。笔记和任务列表可直接用 Ctrl/Cmd 点击切换一行、Shift 点击从 anchor 连续选择当前可见/排序后的范围，普通点击在多选模式下收敛为单行，anchor 在多次 Ctrl 切换间保留。右键多选时打开批量菜单：笔记是复制/转为任务/取消多选/移入回收站，任务是复制/完成/取消多选/移入回收站；右键未选中的行先按该项收拢选择再打开批量菜单。菜单统一为 252pt 宽、38pt 行高、14pt 圆角、8pt 内边距、17pt 图标、13.5pt 文字，页面、侧栏固定项、块、笔记/任务、清单及颜色子菜单、斜杠和 @ 建议都使用同一 `menu_panel/menu_row` 规格；打开前按实际动作与分隔线数量计算高度并钳制到窗口。
- 理由：用户 2027-01-02 指出其他文档悬停有三点、笔记/任务应像文件系统一样用 Ctrl/Shift 多选并在多选后右键出批量菜单，同时认为整个程序菜单不够好看。旧实现把“进入多选”当成一个必须先按的模态开关，右键又复用单行菜单，既难发现也不符合文件管理器的手感；菜单规格分散导致长菜单尺寸和视觉不统一。
- 验收：`view_tests::a_page_row_more_button_opens_the_page_context_menu` 验证按三点会打开同一页面菜单；`ctrl_and_shift_click_select_a_visible_note_range`、`ctrl_click_toggles_one_note_out_of_a_range`、`ctrl_and_shift_click_select_a_visible_task_range` 验证 Ctrl 切换、Shift 连选、anchor 保留和可见顺序；`a_right_click_on_a_multi_selection_opens_batch_note_actions` 验证多选右键显示批量动作并把所选笔记批量转为任务。全量 lib 81 项全过；bin 串行 169 项中 163 过 / 6 失败，6 项仍为改动前已有的跨块拖选/导轨失败。完整菜单视觉的真窗检查与随版本部署记录见 `docs/DELIVERY-STATUS.md`。

## 测试与验证命令不再弹控制台窗口（2027-01-02）

- 旧行为：`tools/run-tests-hidden.ps1` 以 `CreateNoWindow = $false` 启动 cargo，只靠 `WindowStyle = Hidden`；`UseShellExecute = $false` 时后者被 Windows 忽略，因此每次测试/构建仍会出现可见控制台。上一轮为了编译检查还多次直接调用 `cargo check`，同样各自弹窗。此前用 CUA 目测“没有控制台”漏掉了启动瞬间的窗口。
- 新行为：测试入口设 `CreateNoWindow = $true`；新增 `tools/run-cargo-hidden.ps1` 供 `cargo check/build/fmt/clippy` 使用，同样不创建控制台并隐藏窗口；`AGENTS.md` 禁止再从可见控制台直接验证型 cargo。应用内已有的 `system_palette_id` `reg` 子进程仍使用 `CREATE_NO_WINDOW`。
- 理由：用户 2027-01-02 反馈测试仍连续弹出没有意义的 CMD/终端窗口，要求以后测试不再弹窗。
- 验收：用一个独立 PowerShell 观察器每 10ms 调用 `EnumWindows`，只统计检查开始后出现的新窗口（忽略检查开始前就存在的 Windows Terminal 自身 UI）。通过测试入口运行会调用 `reg` 的调色板测试、完整 lib 81 项、完整 bin 串行 169 项（163 过 / 6 个既有失败），以及通过新入口运行 `check --all-targets`，监控结果均为 `VISIBLE_CONSOLE_LIKE=0`、`ALL_NEW_VISIBLE=0`。这次改的是验证工具和约定，不改变应用运行行为，也不重新发版。

## 画板成为页面级对象，并补齐节点与大纲呈现（2027-01-02）

- 旧行为：画板只能在进入某个文档页后再从标题栏的“画板”按钮打开；目录里没有画板类型，也没有“新建画板”的入口，只能先建普通页面再点开画板。画板节点只能从已有页面中逐个挑选，绑错页面时只能删掉节点重加（会丢位置和连线）；没有文字流/大纲式呈现。标题栏“画板”按钮本身仍保留，但它是唯一入口。
- 新行为：**画板是一种页面视图**。工作区 `＋` 打开统一创建菜单（新建页面/新建画板），页面右键有“新建子画板”，命令面板有“新建画板”。新建画板会创建一个普通页面并挂上 core board，打开后直接是画板模式；该页面在页面树/收藏/最近中与普通页同级，保留标题、父子层级、收藏、锁定、搜索和删除，并带一个画板标记。`＋ 新建节点` 打开带名称输入和已有页面列表的面板：输入名称会创建子页面并立即绑定成节点，新建后仍在画板；下方列表可绑定已有页面。选中节点后可用“绑定页面”换绑，core 的 `BoardCatalog::set_node_page` 保持节点 UUID、形状、网格位置和全部连线，只写一条 `BoardNodeSet`。工具栏可在“画布”和“大纲”之间切换：大纲用画布顺序取根、把有向边变成缩进层级，节点标题和页面首段正文可以换行，页面已删除的节点/环/不可达节点仍然显示，不会消失。节点仍必须绑定一个页面；没有引入脱离页面的自由节点。
- 理由：用户 2027-01-02 反馈“画板也应该像是页面一样，有相同的权重，可以放在目录中，而不是进入页面后在标题栏点画板”，并要求补齐添加页面时添加画板、新建节点、绑定页面以及幕布式展现方式。把画板放进现有页面树而不是再造一棵树，能让标题、层级、收藏、锁定、搜索、删除和拖拽/缩进直接复用并保持两边一致；节点必须有页面则保持现有 core 共享模型和同步格式不变。
- 验收：core 新增的 `rebinding_a_node_keeps_identity_edges_and_rejects_duplicates`、`board_node_pages_and_rebinding_preserve_identity_edges_and_parent` 通过；GPUI 新增 `board_outline_rows_follow_edges_and_keep_cycles_visible`、`a_board_is_created_as_a_page_from_the_workspace_add_menu`、`a_board_picker_creates_a_node_page_and_rebinds_without_losing_edges`、`a_board_outline_is_the_same_graph_in_wrapping_rows`，覆盖从目录创建、页面树标记、创建节点页、换绑保留边/位置/形状、大纲根/子/环和布局切换。core 全套 334 lib + 22 backup + 3 board + 9 find + 70 markdown + 18 search + 52 storage 全绿；GPUI lib 82 项全绿，bin 串行 173 项中 167 过 / 6 个既有跨块拖选/导轨失败。本轮只改 GPUI 桌面端；同步线协议未变，Android 可继续同步这些页面和画板行，但 Android 的画板一等入口尚未跟进。

## 块菜单“转换为”保留文本、背景色色板可读可点（2027-01-02）

- 旧行为：块右键菜单的“转换为…”以及快捷类型格复用了斜杠命令的转换路径。斜杠路径需要先删掉块开头的 `/命令`，但普通文本块没有这个前缀，于是传入空串的 `convert_prefix` 把正文整个清空——把任意文本块转成标题/列表后，块只剩一个空壳。背景色色板是 222pt 面板里 19pt 的无标签色块，颜色名称、当前选择不可见，鼠标命中和视觉都难以判断是否生效。
- 新行为：块菜单的转换改为独立的 `change_block_kind_for`，保留原块文本；页面转换继续用原文做子页标题，数据库转换用原文做数据库名，图片/文件转换保留文字作为 caption；只有真正的斜杠菜单仍走带前缀清理的旧路径。背景色/文字色面板改成 252pt 菜单式列表：标题、10 个带名称的颜色行（无背景/默认文字、灰、棕、橙、黄、绿、蓝、紫、粉、红）、16pt 色块、当前颜色勾选、键盘选中高亮；打开时选中当前颜色并钳制到窗口内，点击后立即应用、关闭、持久化并支持撤销。
- 理由：用户 2027-01-02 反馈块菜单里的“转换为”和“改背景颜色”像没有实现好。这是可复现的数据丢失（转换清空文本）和可用性缺陷，不是外观偏好。
- 验收：`view_tests::block_menu_conversion_keeps_the_blocks_text` 从真实渲染的块菜单点击“转换为… → 标题 1”，断言 `Heading1` 且“保留这段文字”完整；`view_tests::block_menu_background_picker_applies_a_named_color` 打开背景色面板并点击黄色色块，断言 `block.background == ColorKind::Yellow`、正文不变、面板关闭。完整 bin 串行 175 项中 169 过 / 6 失败，6 项是改动前已有的跨块拖选/导轨断言；斜杠菜单回归 `slash_insert_menu_filters_the_whole_line_while_conversion_ignores_the_prefix` 通过。旧的 `change_block_kind` 格式栏路径也改走同一保文本入口。
- 交付复测（0.1.86）：隔离真窗里 `keepthis` 转成 H1 后文字保留并呈现标题样式；新背景色面板显示“无背景”勾选与 10 个具名颜色，点击“黄色”后块背景变为深黄褐色且正文保留。

## 笔记/任务面板的间距、层级与窄列响应修正（2027-01-02）

- 旧行为：笔记页把批量、排序、多选放在标题下方另一行，任务页又在已有六个标题操作之外重复一行“排序/批量”，导致标题下出现大段空白且视觉轴线断裂；笔记标题 16pt、任务标题 19pt，任务折叠分组行和顶部标题还显示两个不同的名字（“今日任务”与当前“收集箱”）。笔记行左侧缩进过大，时间列 74pt，正文与标题、分隔线的对齐松散；笔记新建 FAB 50pt、任务 FAB 44pt，任务快捷添加 40pt。任务折叠箭头使用的 `chevron-down` 图标没有内嵌，所以展开态实际上一直是空字形。
- 新行为：两类面板共用标题/操作单行：标题 19pt semibold、行高 26pt，计数 12pt，操作保持 28×28 但按主次着力——新建是唯一强调色，工具项默认 muted、批量/多选打开时才亮 accent；正常状态不再渲染第二排稀疏工具栏。任务页标题改为当前智能视图或清单名，原分组行并入标题：折叠箭头在前，标题只出现一次；点击箭头仍折叠/展开任务。任务详情打开、列表窄到 320pt 时按钮收紧到 24×24、隐藏计数、保留折叠箭头与视图名，避免被挤没或换行。快速添加框 36pt 高、10pt 横向内边距、8pt 图标文字间距。笔记列表行改为 12pt 横向内边距、14pt 纵向内边距、64pt 时间列和 12pt 列间距（卡片模式保留原 24/15/74/16）；两个新建 FAB 统一 48×48、24pt 圆角、24pt 右边距，任务 FAB 继续停在页脚上方。新增 `icons/caret-down.svg`，任务折叠箭头改用 caret 字形。
- 理由：用户 2027-01-02 明确说整体风格没问题，问题在间距、对齐、层级等细节不够生产级。旧布局不是配色或风格缺陷，而是操作没有聚合成一条轴线、列表缩进失衡、宽度不足时标题被挤掉，以及任务标题与列表当前视图不一致；这些都可以在不改配色、不重做信息架构的前提下修正。
- 验收：`view_tests::the_organizer_toolbars_fit_on_their_title_rows` 断言笔记/任务操作与标题同一行、正常笔记列表无 `organizer-note-toolbar`、首条笔记在标题后 12pt、任务详情窄列下操作收紧为 24pt、标题组保留至少 80pt、快速添加 36pt 且距标题 12pt；`view_tests::the_task_heading_names_the_selected_view_or_list` 覆盖收集箱/今天/已完成/自定义清单/智能视图优先/任务看板/回收站标题；`icons::tests::caret_down_is_embedded_for_collapsible_sections` 验证内嵌资源中有向下 caret。完整 GPUI lib 82 项全过；bin 串行 178 项中 172 过 / 6 失败，6 项仍是改动前已有的跨块拖选/导轨断言。隔离真窗实拍与 0.1.87 交付见 `docs/DELIVERY-STATUS.md`。

## 菜单按 Quiet.md 当前组件规格重做，页面“…”改成真正的文档菜单（2027-01-02）

- 旧行为：菜单仍沿用 252pt 宽、38pt 行、8pt 内边距、2pt 间距、14/9pt 圆角、17pt 图标和 13.5pt 字，比 Quiet 当前浮层厚重一整档；打开任一菜单时第一行被默认点亮。块菜单顶部还塞了一组 12 格快捷类型宫格，而 Quiet 的块菜单只有动作行。顶栏“…”在笔记、任务、画板和设置页同样显示；打开后是一个 720pt 宽、可换行的横向设置条，并绘制在 topbar 子树内，正文后绘制时会压住“全部笔记”等标题文字。条里还混入全局主题和保存快捷键，且“字体”只能循环切换。
- 新行为：对照安装的 Quiet 0.2.20 及 `s1dashu/quiet-md@2c9c7f0` 的 `src/design/menu.rs`、`src/design/mod.rs`，把共享菜单统一到当前 Quiet 规格：文档/编辑器菜单 256pt、侧栏/整理器菜单 224pt，32pt 行、4pt 面板边距、无行间距、4pt 行圆角、8pt 面板圆角、14/20 字、16pt 图标、0.5pt 内缩分隔线；面板使用主题的 elevated 背景和 border 边框。菜单打开时没有默认高亮，按 ↑/↓ 后才显示键盘选中行。块菜单删除快捷类型宫格，只保留动作行（颜色、确认、子菜单及悬停态与 Quiet 同构）。
- 页面菜单：顶栏“…”只在文档表面出现，笔记/任务/设置/画板隐藏；进入这些区域或切换页面会关闭菜单。浮层移到 root，锚到点击的“…”下方并按窗口边缘钳制，改为 256pt 纵向菜单，行高 32。菜单只包含页面自己的选项：设置图标、添加/更换封面、已有封面时可移除封面、锁定/解锁、版本历史、反向链接（当前打开则勾选）、默认/衬线/等宽字体（当前字体勾选）、全宽、小号文字（当前值勾选）。全局主题和“保存 Ctrl+S”不在页面选项里；字体可精确选择且迁移了原循环入口；图标选择器仍从“设置图标”行展开。
- 理由：用户 2027-01-02 上传了 Quiet.md 的菜单、GPUI 当前块菜单和错位页面选项条三张截图，要求按 Quiet 代码复刻菜单，并指出页面选项的显示和内容都不对。核对发现原 `reference/slint-desktop` 是更早的 Quire Slint 版，行高 30/宽 184，不是图一的 Quiet 当前版；因此按实际安装版的 0.2.20 源码和当前仓库 commit 取值。默认首行高亮、横向设置条压在正文上、在无文档的笔记页展示页面选项、混入全局主题/保存，都属于可复现的可用性问题，不是审美偏好。
- 验收：`view_tests::menu_metrics_follow_quiets_current_popover`；`the_block_menu_is_compact_and_has_no_quick_grid` 从真实渲染的块菜单验证 256pt 宽、32pt 行、初开无选中行且无快捷宫格；`the_page_menu_is_vertical_and_only_belongs_to_documents` 从真实点击顶栏“…”打开，验证 256pt 菜单、图标行 32pt、页面选项各行存在、主题与保存不在其中、点击“全宽”后设置与菜单状态正确，再走真实侧栏点击进入笔记后菜单状态关闭且页面选项不可用；`next_menu_selection` 单测补充无选中起点的上下导航。真实窗口截图确认块菜单/页面菜单/页面行菜单的间距、圆角、悬停与分隔线，并确认笔记页顶栏不再出现“…”和选项条。完整 GPUI lib 82 项全过；bin 串行 181 项中 175 过 / 6 失败，6 项仍为既有跨块拖选/导轨断言。

## 笔记/任务排序改为选择菜单（2027-01-02）

- 旧行为：笔记标题栏的排序按钮每点一次就把 `note_sort_mode` 从最新创建切到最新更新、按内容、手动排序；任务排序也以 `% 3` 在手动、截止日期、优先级之间轮转。用户看不到全部选项，也无法直接选目标状态。
- 新行为：点击排序只打开一个 224pt 宽、32pt 行高的 Quiet 式选择菜单，当前模式带勾。笔记提供最新创建/最新更新/按内容/手动排序，任务提供手动顺序/截止日期/优先级；只有点击某一项才改变模式并关闭，当前项保持原值。打开过程中点击外部、Escape 或切换区域都会收起，不会偷偷改变排序。排序模式仍只保存在本次会话的视图状态，不写数据库。
- 理由：用户 2027-01-02 明确指出“排序不是切换，应该弹出菜单选择具体方式”。循环按钮隐藏选项、容易误触，也无法在多个实时列表中建立可预期的操作模型。
- 验收：`view_tests::organizer_sort_buttons_open_a_menu_and_select_a_mode` 从真实笔记/任务按钮点击：断言打开后模式不变、菜单宽 224pt、各行 32pt、四/三个选项齐全，选“按内容”后 `note_sort_mode == 2` 并关闭，选“优先级”后 `task_sort == 2` 并关闭。全量 GPUI lib 83 项通过；bin 串行 182 项中 176 过 / 6 失败，6 项仍为既有跨块拖选/导轨断言。

## 画板成为真正的页面类型（`PageKind`），不再由页面是否包含 board 决定（2027-01-02）

- 旧行为：业务上仍写着“页面可挂一块 board”：`Page` 没有 kind，`Board` 以 `page` 作为 owner/唯一键，界面多处用 `has_board_for_page` 决定是否画板标记或打开画板；文档顶栏还有“画板/返回文档”开关，可以把任意已有文档页变成 board（以及反向），所以画板仍是某个页面内部的一种视图。旧库能把一篇有正文的页面和它的 board 同时存着。
- 新行为：`PageKind::{Document, Board}` 是 `Page` 的必填属性，每个目录条目从创建起就是其中一种。`Session::create_board_page(parent)` 直接创建 `kind = Board` 的页面并给该页建立自己的 board 内容行；没有“先建普通页再挂 board”的步骤，也没有从文档切到画板的顶栏开关。`board_mode` 只读 `page.kind`；页面树/收藏/最近/搜索的 board 标记均读 kind，不再调用 `has_board_for_page`；移动、收藏、收藏夹层级、锁定、搜索、删除、父子和顺序仍共用页面的机制。画板页不再获得默认空正文，也不在 board 父页正文里添加页面卡片；文档父页仍正常把子画板作为页面卡片。删除画板页仍由同一 PageDeleted 及 board 外键级联清理。复制画板页时会复制 board 内容：节点/边获得新 UUID，保留目标页、形状、网格位置、虚线和箭头；文档页复制逻辑不变。
- 迁移与同步：SQLite schema 升到 32，`pages.kind` 以带列存在性检查的 backfill 添加（重复运行/老测试回放不报 duplicate），并把已有 `boards.page` 对应页面回填为 board；repository load 再按 board 行校正旧壳写入的形状。同步 `SPage` 增加带 serde 默认值的 kind，旧端缺省时由 board 行反推，合并结果和 `from_json` 都做同一归一化。这使得 `v31` 旧库升级、旧端同步、全新库创建三条路都不会把 board 当作普通页面。
- 理由：用户 2027-01-02 再次强调画板要与页面同等处理，而不是“某个页面里面是否含有画板”。仅把画板显示在目录里不够；必须消除页面可挂/可切的 board 语义、独立决定页面类型，并让旧数据迁移到同一模型。
- 验收：core 的 `PageKind` 结构与读写、迁移 32 的 v31 回填 `v31_libraries_backfill_board_pages_as_the_board_kind`、板面复制 `duplicating_a_board_copies_nodes_and_edges_with_fresh_identities` 全通过；core 全量 335 lib + 20 backup + 4 board + 9 find + 70 markdown + 18 search + 52 storage 通过（原有 ignored 保留）。GPUI 的 `a_board_page_opens_as_a_board_and_the_document_has_no_board_switch` 验证画板页直接打开 board、顶栏无 board 开关、切到文档页恢复文档再切回 board；`duplicating_a_board_page_copies_its_kind_and_canvas` 验证复制页仍是 Board 且节点/边保留；`the_board_renders_fixed_nodes_and_persists_links`、`a_board_outline_is_the_same_graph_in_wrapping_rows`、`a_board_is_created_as_a_page_from_the_workspace_add_menu` 等回归通过。真实 0.1.89 窗口截图确认“高性价比”以独立画布页面打开，顶栏无“返回文档/画板”开关。

## 顶栏改为 Quiet.md 的无分割线布局，文档“…”菜单带你所说的页面设置弹窗（2027-01-02）

- 旧行为：内容顶栏 32pt 高、底部有 1px 分割线；左侧是文件夹图标 + 当前页标题，`…` 紧贴标题；右侧窗口按钮是 28×28、无竖线；页面菜单虽然已收窄成 256pt 纵向列表，但打开后仍是平铺的图标/封面/字体/宽度/小字/反链行，没有 Quiet 的“页面设置 / 视图 / 复制 / 导出”子菜单，也没有三张页宽选择卡。
- 新行为：顶栏按 Quiet 的 `HEADER_H=40` 规格实现，无底部分割线；左侧 `Quire › 祖先 › 当前` 面包屑（祖先可点击，长链折叠中间），右侧 `+ · 搜索 · …` 32×32 按钮在 163pt 窗口控制区之前；侧栏顶部行同步 40pt；窗口控制区改成 1pt×18pt 竖线 + 三个 32×32 按钮（7pt 外边距）。`…` 主菜单 256pt，页面设置 288pt 左侧子菜单含“为当前窗口选择合适页宽”的 66pt 标准/较宽/全宽三卡与设置图标/封面行；视图 288pt 子菜单含字体、小号文字、显示反向链接；复制/导出 224pt；子菜单首行与打开它的行平齐、距主菜单 4pt，左边放不下时翻到右侧。较宽为 920pt 本地偏好，全宽继续写 core `full_width`，标准为 760pt。
- 理由：用户 2027-01-02 上传 Quiet Notes 截图，直接要求 GPUI 画面向其靠拢，并点名三点在右、顶部无分割线、页面设置等以弹窗形式呈现。这是明确的视觉与交互方向变更；旧平铺菜单既不符合参考图，也把“页面设置”和页面身份/视图开关混成同一层。保留 GPUI 已有的图标、封面、字体、小字、反链、版本历史、收藏/锁定、子页面、副本、模板、复制 Markdown、导出、设置与删除能力，只是按 Quiet 的信息层级重新归组。
- 验收：`view_tests::the_document_menu_hangs_right_and_opens_page_setup_beside_it` 从真实渲染点击验证锚点/宽度/高度/子菜单 4pt 间距与首行齐平、三张宽度卡、宽 920/全宽 1120/标准 760、视图开关与 Esc 分层、复制动作；`the_top_bar_names_the_current_page` 验证 40pt、面包屑根/祖先/当前、右侧按钮及 163pt 保留区、祖先点击回页；`the_content_navigation_bar_follows_the_ui_scale`、`the_title_bar_window_buttons_are_the_systems_and_close_saves_first` 同步验证缩放与 32pt 窗口按钮几何。隔离 1280×800 深色真窗实拍确认顶栏无分割线、右侧 `+ 搜索 …`、主菜单与页面设置左右两栏、三张宽度卡及选择“较宽”后的正文列宽变化（图存 `.scratch/quiet-header-page-settings.png`）。`cargo check --all-targets` 通过；GPUI lib 83 项全过；bin 并行 175 过 / 7 失败，其中 6 项为既有跨块拖选/导轨断言，另一项为 `the_content_navigation_bar_follows_the_ui_scale` 在并行套件中读到全局缩放 1.0（单独运行通过）。`--smoke-test` 两次均在既有 MCP 响应等待处超时，未覆盖到本轮菜单段。

## 历史混合页迁回正文页并拆出同级画板（2027-01-02）

- 旧行为：迁移 32 把旧库里所有带 board 行的页面都标记为 Board；如果该页同时存有历史正文块（0.1.85 前“页面里的画板”可以把两者并存），正文仍在数据库中但画板页不显示，用户的关键内容不可见。
- 新行为：迁移 33 只对“kind=board、有 board 行、且有真实正文内容（存在非空文本/非段落块，或多于一个占位块）”的历史页做拆分：原 Page 的 kind 改回 Document，原 blocks 原样保留；board 行迁到一个新建同父级 Page（kind=Board），标题保留原名或追加“ 画板”，board uuid、节点与连线不变；`gpui.board.layout` 本地偏好随 page id 迁到新画板页，旧 board.view 偏好移除。只有单个空白占位段的旧画板页继续作为 Board。
- 理由：用户确认“要迁移，目前的画板没那么重要，但原本的正文比较重要，原本的画板都是随手创建的”。因此不能隐藏原正文，也不能丢掉原画板数据；拆成正文页和同级画板页最稳妥。此迁移在 core 中执行，使 0.1.89 已迁移过的真实库也能在 0.1.90 自动修复。
- 验收：core `board_test::legacy_hybrid_pages_keep_their_body_and_move_the_board_to_a_peer` 从 v32 混合夹具断言原页恢复 Document、正文块仍在原页、board 移到新 Board 页并指向其 page id；真实 0.1.90 启动后旧页“高性价比”直接显示其原正文，同时目录出现同级“高性价比 画板”。核心测试 `board_test` 5/5 通过；GPUI lib 83 全过，bin 182 项中 176 过 / 6 既有失败。

## 块操作栏贴住首行、进入文档栏声道，弹窗阴影改为 Quiet 的深软落影（2027-01-02）

- 旧行为：`centered_document_column` 只按页面设置给出的文字宽度居中，行自身有 `pl(44)`，而块手柄用 `left:-44` 放到行外：全宽时整根手柄被 `List` 的水平 paint mask 裁掉，窗口化时更看不到；同时行内 44pt 与行外 44pt 叠加，手柄离正文约 46–88pt。手柄又用 `pt(2)` 挂在行顶，而标题行顶部含折叠上边距，所以 H1/H2/H3 的 H1 或 grip 按钮浮在标题上方。`menu_panel` 和多数浮层用 GPUI `shadow_lg`（黑 10%、y10 blur15 spread-3），在深色底上几乎看不到边缘阴影。
- 新行为：44pt 块操作声道成为居中列的一部分（列外宽 = 文字宽 + 44，内容区左内缩 44）；行不再重复 `pl(44)`，手柄 `left:-44` 正好落在声道内，手柄与正文左缘间距 ≤2pt，标题与正文左缘对齐，标准/较宽/全宽/窗口化都在 List 裁切矩形内。手柄垂直位置取块首行：内容顶 + `(行高 - 28)/2`，行高与输入排版共用 `block_line_height`（当前设计尺度、代码/小字各自的字号），代码/标注用其 6/12pt 卡片内边距；hover 热区仍覆盖整行高度。所有原 `shadow_lg` 浮层（`menu_panel`、页面设置、数据库行菜单、命令面板、版本面板、对话框、通知、FAB 等）改用 `popover_shadow`：深色 60% 黑 y12/blur32/spread-8 + 35% 黑 y4/blur10/spread-4，浅色 14% 黑 y8/blur24/spread-6 + 6% 黑 y2/blur6/spread-2；拖拽预览使用单独的深落影。
- 理由：用户 2027-01-02 给出两张截图，指出全宽下块操作栏被遮挡、窗口化完全看不见、标题与 H1 按钮明显上下错位、手柄离块太远，以及菜单没有边缘阴影显得不高级。这些是可复现的布局/渲染缺陷（手柄栅栏在 List mask 外、行顶 padding 与折叠 margin 叠加、默认阴影在深色面几不可见），不是风格偏好。
- 验收：`view_tests::the_block_rail_hugs_its_first_line_in_full_and_windowed_layouts` 用 1536×864 全宽与 1000×700 窄窗真渲染，断言 H1/正文手柄中心与首行中心误差 ≤1pt、手柄在 `document-list-scroll` 左边界内且距行左 ≤2pt、窄窗仍可见不压文；`document_column_is_centered_in_the_available_viewport` 更新为含 44pt 声道后的 x=154/宽 760；`menu_metrics_follow_the_spacing_scale` 断言深浅两层阴影的透明度、blur 与 spread。`cargo check --all-targets` 通过；GPUI lib 83 全过；bin 全量 183 项并行 180 过 / 3 失败，其中导航历史与画板节点两项单独运行通过，`the_rail_handle_survives_the_drag_it_started` 仍为既有失败。隔离 `%TEMP%` 数据库真窗实拍确认全宽与窄窗手柄位置、标题/正文对齐及菜单新阴影（`.scratch/quiet-rail-heading.png`、`.scratch/quiet-rail-narrow.png`、`.scratch/quiet-menu-shadow.png`）。

## 主壳与阅读区收敛到 8pt 间距、统一字阶与阅读起点（2027-01-02，用户要求）

- 旧行为：虽然参考 Slint/Quiet 已带来 4/8/12/16/24/32/64 的部分数值，但主壳与文档区仍混有大量“手感值”：侧栏默认宽 260、左右内距 8、条目高 26、图标 13、分组标签 11、项与组没有统一间隔；顶栏 40 高、动作按钮 32、面包屑 14、路径与正文左缘相距约 110pt；标准文档列 760、头部上距 72、标题 34/55.25、正文 15/22、段落上下距 13/13、H1 21/27、H2 19/25、H3 18/24；菜单面板 padding 4、行高 32、行内距 8、行圆角 4、分隔线上下 4。同一界面里 13/17/22/27 这类刻度外数值并存。
- 新行为：`src/view.rs` 集中定义间距刻度 `SPACE_1..SPACE_16`（4/8/12/16/20/24/32/48/64）与字阶 `TYPE_XS/SM/BASE/CODE/LG/H2/H1`（12/16、14/20、16/26、14/20、20/30、24/32、40/48）。侧栏默认 256、内距 12；条目行 32 高、左右内距 12、图标 16 + gap 8、文字 14/20、圆角 8；分组的可点击标签（收藏/最近/工作区）为 12/16 低对比，与上一组间隔 24，组内标签到条目、条目与条目间隔 8；侧栏顶行 56。顶栏 56 高，幽灵按钮 36×36、图标 16、圆角 8、按钮间距 8、左内距 16；面包屑 13/20；窗口控制区重算为 1pt×16pt 分隔线（左右 12）+ 三个 36pt 按钮（左右 8）= 181pt。标准文档列 720、居中，上下各 48（头部 48，列表尾 drop-tail 48）；页面标题 40/48、下距 32；正文 16/26（约 1.6，小号文字模式 14/20）；手写块 H1/H2/H3 为 40/48、24/32、20/30，上/下距 48/32、48/16、32/12；段落上 16 下 24，折叠后段距 24；列表项 8/8、子块首项 8；代码 14/20。新增 `document_text_left`，顶栏 `Quire › …` 路径的根文本与页面标题、正文共用同一条左基线。共享浮层（文档菜单、块菜单、排序、斜杠/@、数据库行菜单等经 `menu_row/menu_panel/menu_rule` 的面板）面板 padding 8、行高 36、行左右内距 12、行与面板圆角 8、分隔线上下 8（`MENU_RULE_HEIGHT` 16.5）；`menu_height` 与页面菜单锚点（顶栏下 8）同步更新。块菜单、斜杠菜单等实体行/提示行也改读同一行高与内距。
- 理由：用户 2027-01-02 给出间距/字阶 token 与位置映射表，并说明目标是让留白按意图分层（8 相关内容、16–24 分组、32–48 分区，页面级只落 8 的倍数，4 仅用于组件内部）而不是按感觉调；同时点名大标题与正文左缘不齐、段间距与行距同量级、菜单几何偏紧。该表与之前复刻 Quiet.md 的菜单/顶栏几何（32 行、padding 4、40 顶栏、760 列）明确冲突。本次按用户最新明确数值执行 token 化；它是有意的视觉偏离，不回写为“Quiet 原样”。`TYPE_CRUMB` 采用用户表中单独指定的面包屑 13px（字阶表没有 13，此处以映射表为准）。段落采用上 16 下 24，是为了在现有“取较大者”的折叠模型下同时得到：段段 24、H1→段 32、H2→段 16、段→H2 48。
- 已知边界：本轮只改主壳与文档阅读区及共享菜单；整理区（笔记/任务）、设置页、数据库/画板视图内部的旧自定义间距与字号未全量替换，也未加“禁止刻度外数值”的 lint。篇幅/反链等其他文档内小部件只做了随手的邻近数值收敛。窗口被用户拖拽后持久化的侧栏宽度仍被尊重（仅默认值改为 256；旧设置字面值 260 不会迁移）。H2 真窗实拍未完成（输入焦点被用户占用），仅由单元测试与几何读数验证。
- 验收：`cargo check --all-targets` 通过；GPUI lib 83 项全过；bin 串行 184 项中 183 过 / 1 失败，失败项 `the_rail_handle_survives_the_drag_it_started` 与本轮无关且在本轮之前已失败。新增 `the_shell_follows_the_spacing_scale`（token 值、默认 256 侧栏、12 内距、32 行高、8 行间隔、56 顶栏/侧栏顶行、标题与首块同一左缘、`document_text_left` 计算）；`the_top_bar_names_the_current_page` 增加顶栏 56/按钮 36 与面包屑根文本 x == 页面标题输入框 x 的断言；`menu_metrics_follow_the_spacing_scale`、`the_document_menu_hangs_right_and_opens_page_setup_beside_it`、`the_block_menu_is_compact_and_has_no_quick_grid`、`organizer_sort_buttons_open_a_menu_and_select_a_mode` 更新为 36 行/padding 8/内距 12/圆角 8/规则 16.5/菜单 y=64；`the_typography_follows_the_reading_scale`、`the_block_margins_collapse_to_the_larger_margin`、`the_document_is_set_in_the_reading_scale`、`the_block_gaps_follow_the_collapsed_margins` 覆盖 40/48、16/26、24/32 与折叠后的 24/48/32；`the_content_navigation_bar_follows_the_ui_scale` 与 `the_title_bar_window_buttons_are_the_systems_and_close_saves_first` 更新到 56 顶栏、32 侧栏按钮、36 窗口按钮、4/8 间距与 8 右侧留白。隔离 `%TEMP%` 新库 + debug 真窗（1280×800、midnight）实拍确认：侧栏 256/内距 12、条目 32/间隔 8、分组标签与页面行、顶栏 56、面包屑与标题同 x、标题 40/48、正文 16/26、两段间距 24；截图 `.scratch/spacing-scale-1280x800.png`。临时进程、窗口与数据库已清理；用户正在运行的 0.1.90 未被替换。

## 窗口壳按 Windows 标准、主壳响应式断点、DWM 圆角与纯黑画布（2027-01-02，用户要求）

- 旧行为：三键被当作 8pt 内容，自绘为 36×36 圆角幽灵按钮并加 8pt 外边距和 1pt 分隔线（窗口控制区 181pt）；顶栏其余内容缩放时它们一起缩放。布局只有一种：窗口缩小到 900/600 宽时侧栏仍占 240/默认宽度，正文被挤成细条；主窗口最小尺寸 924×591；暗色主画布是 #1a1d21 等深色而非纯黑；自绘透明标题栏窗口没有显式向 DWM 要标准圆角。上一节中 36pt/181pt 窗口控制区、默认 256 侧栏（范围至 480）的数值由本节取代。
- 新行为：① 三键改为 Windows 11 标准 `caption_button`：46×32、gap 0、贴死右上角、无圆角无描边，整块背板 hover/pressed（平色暗主题 hover 9%/pressed 16% 前景白，浅色 6%/10% 黑），关闭 hover #C42B1C、pressed #B0281A 且图标转白；图标为 `Segoe Fluent Icons` 的 E921/E922/E923/E8BB（最大化/还原随状态切换）；尺寸用原始 `gpui::px`，只随 OS DPI 缩放，不随 Ctrl+= 应用缩放，窗口大小变化与最大化都不改尺寸。`WINDOW_CONTROLS_WIDTH=138`，标题栏 `.pr` 用原始像素；页面菜单/加号菜单锚点按 `138/ui_zoom` 换算。② 响应式断点按窗口有效宽度（GPUI 逻辑像素 ÷ 应用缩放）：≥1008 宽屏——侧栏可拖 200–244（默认 240，旧保存值超界被钳回）+ 正文 720 居中；641–1007 中屏——侧栏收成 72pt 图标栏，笔记/任务/搜索/设置图标留在原 x（12pt 内距不变），隐藏标题、历史/新建/停靠切换和页面树，保留收起按钮，文档区左右内距 24；≤640 窄屏——内容占满全宽、侧栏改为左侧绝对定位浮层抽屉（带 popover 阴影，不占布局宽）、正文左右内距 16，单栏无横向挤压。文档区侧向内距与 `document_text_left` 同步分档，顶栏路径在宽/中屏与标题、正文同一左基线；`centered_document_column` 内层补 `min_w_0` 防止内容撑住不缩。`src/main.rs` 的 `window_min_size` 改为 720×520。③ `platform::sync_window_frame` 用 DwmSetWindowAttribute(DWMWA_WINDOW_CORNER_PREFERENCE) 在窗口化/非全屏设 ROUND(2)、最大化/全屏设 DONOTROUND(1)，创建窗口和每次 bounds 变化时调用；测试构建下跳过（headless 测试窗口无真实 HWND 且其 window_handle 会 panic）。④ `Palette::canvas()/canvas_end()`：`!light && bg == grad2` 的平色暗主题（midnight、graphite、violet、emerald、amber、ocean、rose）主画布为纯黑 #000000；浅色与四套渐变主题保持原色；根背景、全窗 ramp、主题过渡遮罩都用这两个方法。侧栏/菜单/卡片的 elevated 面、强调色和文字色不变。
- 理由：用户 2027-01-02 明确指出三键是 Windows 系统装饰（非客户区 caption button），不该放进 8pt 体系，要求 46×32、gap 0、贴角、Segoe Fluent 图标与关闭红；随后给出“8px 管间距、46×32 管壳、断点管重排”的三层分工，点名窄窗只剩侧栏、正文挤成细条、大窗无限宽的问题，并要求窗口框更圆润、主背景更黑更纯黑。这是用户明确要求的窗口壳与响应式行为变更；不含 core/schema 改动。
- 已知边界：中屏图标栏为了 56–75 宽度隐藏了页面树与分组标签，只保留 笔记/任务/搜索/设置 四个图标入口（页面可通过搜索/Ctrl+K 打开；拉宽窗口后恢复完整侧栏）；抽屉模式因最小窗口 720 在真实窗口不可达，仅由 headless 布局测试覆盖；窗口化阴影依赖 DWM 对 WS_THICKFRAME 窗口的默认阴影，未做像素级验证；caption hover/pressed 与关闭红是常量/样式，未在真窗做鼠标悬停截图；标题栏内容区仍为 56pt，而系统 caption 条带为顶部 32pt，因此三键图标中心 (y=16) 高于应用自己的 36pt 顶栏动作（y=28）。
- 验收：`cargo check --all-targets` 通过；GPUI lib 83 项全过；bin 串行 `RUST_TEST_THREADS=1` 187 项中 186 过 / 1 失败，失败项 `the_rail_handle_survives_the_drag_it_started` 为本轮前既有失败。新增 `the_shell_breakpoints_follow_the_available_width`（320/640→Drawer，641/1007→Rail，1008/1920→Wide）、`flat_dark_themes_open_on_a_black_canvas`、`the_shell_reflows_across_breakpoints`（1280 宽：侧栏 240 且内容条带从侧栏右缘开始；900 宽：侧栏 72、图标内距 12、内容条带宽 828；600 宽：内容条带 x=0 宽 600、抽屉 240 从左边浮出、caption 始终 138×32 贴右）；更新 `the_shell_follows_the_spacing_scale`（默认 240、范围 200–244、rail 72、`document_text_left` 三参及 rail/drawer 值）、`the_sidebar_panel_lays_out_at_the_saved_width`（232）、侧栏拖拽两测试（从 200 起步进 16/32/40 并持久化）、`the_content_navigation_bar_follows_the_ui_scale`（150% 应用缩放下 caption 仍 138×32）、`the_title_bar_window_buttons_are_the_systems_and_close_saves_first`（三键 46×32、y=0、x 相邻 46、关闭右缘贴窗口右缘）。隔离 `%TEMP%` 新库 debug 真窗实拍：1280×800（`.scratch/shell-wide-1280x800.png`）显示纯黑内容区、240 侧栏与贴右上三键；SetWindowPos 到 900×700（`.scratch/shell-rail-900x700.png`）显示 72pt 图标栏、无标题/页面树、正文与路径同 x；`DwmGetWindowAttribute(33)` 实测窗口化=2、最大化=1（最大化为还原图标）；SetWindowPos 请求 600×500 被 OS 钳到 720×520；临时窗口/进程/库已清理。未提交、未发布。

## 撤销纯黑画布，字阶/密度整体降到紧凑桌面档（2027-01-02，用户反馈）

- 旧行为（0.1.92）：平色暗主题主画布为纯黑 #000000；字阶为 H1 40/48、H2 24/32、H3 20/30、正文 16/26（small_text 14/20）、代码 14/20、UI/侧栏 14/20、面包屑 13/20；顶栏/侧栏标题行 56、顶栏动作 36、菜单行 36；段落边距 (16,24)、H1 (48,32)、H2 (48,16)、H3 (32,12)、标题下距 32。
- 新行为：主画布恢复各主题的 `bg`→`grad2`（暗夜蓝 #1a1d21 等原样，四套渐变保留），删除 `Palette::canvas()/canvas_end()` 及纯黑测试。字阶改为 Fluent 紧凑档：`TYPE_XS` 12/16、`TYPE_SM` 13/20（侧栏条目、页面行、收藏/最近、搜索、设置、面包屑）、`TYPE_BODY_SM` 14/20（小号文字正文）、`TYPE_BASE` 16/24（默认正文，中文长文）、`TYPE_CODE` 13/20、`TYPE_LG` 16/24（H3 与正文同号、Semibold 区分）、`TYPE_H2` 20/28、`TYPE_H1` 28/36（页面标题与 H1 块共用）；标题下距 24。顶栏与侧栏标题行 56→48、顶栏动作按钮 36→32（侧栏 32 按钮不变）、`MENU_ROW_HEIGHT` 36→32（面板 padding 8、行内距 12、圆角 8、分隔线高度 16.5 不变）。段落边距 (8,16)（折叠后 16）、H1 (32,16)、H2 (32,12)、H3 (24,12)、代码/标注/表格 (16,16)、列表 (8,8)、CHILD_GAP 8。侧栏条目/图标/gap 32/16/8、三键 46×32、DWM 圆角、最小窗口 720×520、三档断点与 720 列宽未动。
- 理由：用户反馈纯黑主背景“特别难看”，要求改回；并指出上一轮给出的 40/48 + 16/26 是偏阅读型，整套字阶/密度比元宝和 Quiet Notes 大了一档，要求对齐紧凑桌面应用/Fluent 14px 基准（H1 28/36 最多 32/40、H2 20/28、正文 14/20 或 16/22、中文长文 16/24、辅助 12/16 或 13/20、顶栏/控件 40–48/32、段距 16–24），且要求先找全局乘数、不要用 zoom/transform 反向缩放。查证源码没有 `transform`/`zoom`/根字号 18–20/重复 DPR 乘法；GPUI 自身处理一次 OS DPI，`ui_scale::px` 只乘用户缩放设置（默认 1.0），偏大完全来自 token 选择，所以只换 token 表。三键与圆角属于 OS 壳，按要求不随字阶缩放。
- 已知边界：本轮未改整理区/设置/数据库视图内部仍写死的字号；真窗手输两段正文因用户正在使用输入焦点未完成，正文 16/24、H1 28/36 由输入字体/行高测试与几何测试验证；新改动未提交/未部署，正在运行的 0.1.92 仍是旧构建。
- 验收：`cargo check --all-targets` 通过；GPUI lib 83 项全过；bin 串行 `RUST_TEST_THREADS=1` 186 项中 185 过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）。`the_shell_follows_the_spacing_scale` 增加 TYPE_H1 (28,36)/TYPE_H2 (20,28)/TYPE_BASE (16,24)/TYPE_BODY_SM (14,20)/TYPE_SM (13,20)/TYPE_XS (12,16) 与顶栏/侧栏 48、动作 32 断言；菜单测试更新为行 32、`menu_height(4,1)=160.5`、页面菜单 y=56、块/排序/文档/视图菜单行 32；`the_typography_follows_the_reading_scale` 断言 H1 (32,16)/H2 (32,12)/H3 (24,12)/段落 (8,16)/列表 (8,8)/代码等 (16,16)；`the_block_margins_collapse_to_the_larger_margin` 为段段 16、H1→段 16、段→H1 32；`the_document_is_set_in_the_reading_scale` 为正文 (16,24)、H1 (28,36)；`the_block_gaps_follow_the_collapsed_margins` 实测 16/32/16；顶栏/150% 缩放/窗口按钮测试改为 48 顶栏、箭头 y=8。隔离 `%TEMP%` 新库 debug 真窗 1280×800 midnight 实拍确认主背景恢复暗夜蓝、页面标题 28/36、顶栏 48、侧栏 13/20、三键与圆角未变（`.scratch/type-compact-1280x800.png`），临时窗口/进程/库已清理。未提交、未发布。

## 画板“新建节点”默认不再创建页面（2027-01-02，用户要求）

- 旧行为：打开画板节点拾取器时，顶部直接是标题输入框 + “新建并绑定”按钮；提交即 `Session::create_board_node_page`，每次都会在画板页下新建一个子页面再绑定为节点。用户多次添加节点后得到一串“新节点”空页面（真实库现有 172–177、179、180）。
- 新行为：拾取器打开时默认只列出可绑定的已有页面，标题改为“添加节点”，副标题说明“先选一个已有页面作为节点；需要新页面时再点‘新建页面并绑定…’。”。原输入行默认隐藏；点次要按钮 `board-new-page-toggle`（“新建页面并绑定…”）后才展开 `board-new-node-row`，提示“将新建一个子页面并把它绑定为节点。”，placeholder 改为“新页面标题（会创建页面）”，提交按钮为“创建页面并绑定”。`Workspace.board_new_page_form_open` 控制该表单，打开/关闭拾取器或进入画板时重置为 false；`create_board_node_from_draft` 校验该标志，未展开表单时不会创建页面。选择已有页面走原 `add_board_node`，不创建任何页面。空画板提示同步改为“选择一个已有页面作为节点；需要新页面时再单独创建。”数据模型未变：节点仍必须绑定页面（要支持无页面自由节点需改 core 的 `BoardNode.page`、存储、同步模型与 GPUI 以页面为键的选择逻辑，本轮未做）。
- 数据修复：真实库 `%APPDATA%\Quire\quire.db` 的“健身basic”有 166/170/171。166 有 9 块且被父页 168 的 page_ref 块引用，是正本；171 的 9 块与 166 完全相同；170 的 9 个文本与 166 相同但块顺序略有不同；170/171 无子页、无引用、不在画板上。先用临时 Session 维护工具在 `%TEMP%` 数据库副本演练删除，再对真实库调用 `Session::delete_page` 删除 170、171（通过 core 的 PageDeleted，recents 自动更新为 166,167,168,169），重开验证 18 页、`健身basic` 仅剩 166。临时工具与副本已删除。真实库还有 8 个空的“新节点”页（172–177、179、180，各对应高性价比画板的一个节点）保留未删，避免擅自删除用户的画板节点；新版可用“绑定页面”改绑真实页面后再删空页。
- 验收：`cargo check --all-targets` 通过；GPUI lib 83 项全过；bin 串行 187 项中 186 过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）。`a_board_picker_creates_a_node_page_and_rebinds_without_losing_edges` 验证打开拾取器时 `board-new-node-row` 不存在、`board-new-page-toggle` 存在，点开表单后页面数不变，显式提交才创建页面并绑定；新增 `binding_an_existing_page_as_a_node_creates_no_page` 验证打开拾取器与点已有页面均不改变页面数，节点正确出现在画板上。

## 画板节点可以没有页面：仅标签卡片 + 显式建页（2027-01-02，用户要求）

- 旧行为：画板每个节点都必须指向一个页面；拾取器默认提交（旧版为输入名称→“新建并绑定”，0.1.93 为点开“新建页面并绑定…”）会调用 `Session::create_board_node_page` 在画板页下新建子页面再绑定，用户多次新建节点后得到一串空“新节点”页面。0.1.93 只是把建页改成显式次要动作，新建节点仍需绑定页面。
- 新行为（core `1a78e87` + GPUI）：`BoardNode` 增加 `label: String`，label 非空表示无页面节点（画板卡片），空表示页面节点。无页面节点的 `page` 是由 UUID 派生的合成键（`1_000_000_000_000` 起、低于 i64::MAX，永不写入 pages，不撞真实自增 id），保留每板唯一、选择键、现有 Change/SQLite INTEGER/JSON 数字的形态。`BoardCatalog::add_free_node` 新建仅标签节点（空标签默认“新节点”）；`unbind_node` 把页面节点转为仅标签节点（保留 UUID/形状/槽/连线）；`set_node_page` 重绑时清空 label；`duplicate_board` 复制 label 并为无页面节点生成新键。schema 34：`board_nodes.label TEXT NOT NULL DEFAULT ''`（迁移 31 的幂等 DDL 同步含 label，迁移 34 backfill 仅在缺列时 ALTER）；`SBoardNode.label` 带 `#[serde(default)]`，旧端可忽略，旧快照缺该字段也能读。GPUI：`Session::board_add_free_node`/`board_unbind_node`；`create_board_node_from_draft` 默认建仅标签节点（toast“仅添加到画板，未创建页面”），仅 `board_new_page_form_open` 明确打开时才创建页面；拾取器默认输入行（placeholder“节点名称（不需要页面）”、说明“只添加到画板，不会创建页面。”、按钮“新建节点”），次要按钮 `board-new-page-toggle` 切换为页面创建表单（“新建页面并绑定…”/“改为仅新建节点”，placeholder/说明/提交按钮同步）。画布与大纲标题优先显示 `node.label`，只有页面节点丢失页面才显示“页面已删除”；自由节点双击/打开页面给出 toast 不跳转，“打开页面”按钮禁用。核心依赖 pin 到 `1a78e8731667cc2985ad465f6d019c47f1460eb9`。
- 数据清理：用户明确授权清理真实库。对 `高性价比 画板`（页 169）：8 个绑定空“新节点”页的节点转为 label=“新节点”的无页面节点并保留在画板上，删除 9 个空页面（172、173、174、175、176、179、180、182 以及未挂节点的空孤儿页 177）；保留页面节点 `hello`（页 181）。重开验证 schema 34、pages 10（5 模板 + 健身basic 166、钱的作用 167、高性价比 168、高性价比 画板 169、hello 181）、board_nodes 9（8 无页面“新节点” + 1 绑定 hello）、edges 1、recents 自动清理。先前重复的 健身basic 170/171 已删，只剩 166。清理先备份副本演练，工具与副本已删除。
- 验收：core lib 336 通过（新增 `free_nodes_keep_their_label_and_never_need_a_page`：label 保留、每节点唯一键、复制的 label/新键、unbind 保留 UUID 并带标签、重绑清空 label），`board_test` 5 通过；GPUI lib 83 通过；bin 串行 188 项中 187 过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）。GPUI 测试：`a_board_node_is_created_without_a_page`（默认提交后页面数不变、节点 label=“自由节点”、键不属于 pages、选中正确、停留画板、打开页面返回 false）；`a_board_picker_creates_a_node_page_and_rebinds_without_losing_edges` 更新为默认无页面节点表单、点 `board-new-page-toggle` 后才创建页面；`binding_an_existing_page_as_a_node_creates_no_page` 保留。

## 页面列表去掉画板类型徽标（2027-01-02，用户反馈）

- 旧行为：侧栏页面树里画板页行尾带 12pt `board` 图标（`page-board-badge-{id}`），收藏/最近行也带 12pt board 图标；添加节点拾取器的每个页面行还有 board/doc 类型图标。用户看到后认为页面上的画板标志应早已去掉。
- 新行为：画板页在页面树、收藏、最近中与普通页面完全一样，只显示标题和悬停三点；添加节点拾取器的候选行也只显示标题，不再显示类型图标。画板本身仍由 `page.kind` 决定打开为画板；画板工具栏自己的“画板”图标和画板大纲里的“画板页/页面”小字保留（属于画板视图内部）。`a_board_page_opens_as_a_board_and_the_document_has_no_board_switch` 断言 `page-board-badge-{id}` 不存在。
- 验收：`cargo check --all-targets` 通过；GPUI lib 83 过；bin 串行 188 项中 187 过 / 1 既有失败（`the_rail_handle_survives_the_drag_it_started`）。待发布 0.1.95。

## 搜索弹窗与图标选择器补上浮层阴影（2027-01-02，用户反馈）

- 旧行为：页面搜索弹窗 `page-search-panel`（Ctrl+P/侧栏搜索打开，620pt 圆角 elevated 面板）与页面设置里的 `page-icon-popover`（224pt 图标网格）只有 1pt 边框，没有投影，在 elevated 背景上像一块平贴的矩形；其余浮层早已用 `popover_shadow`。
- 新行为：两处都加 `.shadow(popover_shadow(&p))`，与共享菜单使用同一套深浅主题落影。全量审计后其余浮层（menu_panel 系列、命令面板、子菜单、添加节点选择器、链接数据库对话框、数据库下拉、版本历史、批量指令、笔记捕获、通知/toast、侧栏抽屉、整理器 FAB）已带阴影；停靠面板、块内展开区、独立 tooltip/速记窗口不套用。
- 验收：`cargo check --all-targets` 通过；`search` 过滤的 5 个 GPUI 测试全过。已随 0.1.97 发布（功能提交 `c729859`）。

## 顶栏向 Quiet.md 靠齐 + 找到 175% 隐藏缩放（2027-01-02，用户对比图）

- 旧行为：真实库 `gpui.ui-scale-v2 = 1.75` 把整个界面放大 175%；顶栏 48 高、动作按钮 32×1.75=56px 而系统三键按原始 46×32 贴顶显示 → 图一中 `…` 高亮块巨大、三键小且比动作图标高一行、无分隔线。之前“无全局乘数”的结论只查了代码默认值，漏掉用户保存的缩放设置。
- 新行为：真实库缩放重置为 1.0（旧键 `gpui.ui-scale` 一并写 1.0）；`HEADER_HEIGHT` 40、动作按钮 32、圆角 8；三键 46×32 gap 0 保持原始像素并在顶栏内垂直居中（`top=(HEADER_HEIGHT×ui_zoom−32)/2`），右侧贴窗口边；恢复三键左侧 1pt×16pt 分隔线（左右各 12pt，窗口控制区总宽 163，顶栏右保留区用原始像素）；页面菜单与加号菜单锚点贴齐顶栏下缘（y=HEADER_HEIGHT，去掉 8pt 间隙）。DWM 圆角/系统三键尺寸/最小窗口/断点未动。
- 验收：`cargo check --all-targets` 通过；bin 串行 188 项中 187 过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）。顶栏/侧栏标题高、菜单 y、caption 条带 163×32 与垂直位置（100% y=4、150% 应用缩放 y=14）、侧栏箭头 y=4 等断言更新。隔离新库 debug 真窗 1280×800 100% 实拍 `+ 搜索 …` 与三键同一行、分隔线可见、页面标题 28/36；图 `.scratch/quiet-topbar-1280x800.png`。随 0.1.98 发布。

## 窗口模式恢复完整侧栏，去掉大图标栏/抽屉（2027-01-02，用户反馈）

- 旧行为：窗口有效宽度 641–1007 时侧栏自动收成 72pt 图标栏（只显示笔记/任务/搜索/设置图标，隐藏标签、页面树与标题行按钮），≤640 时变成浮层抽屉、正文左右内距变为 16；窗口化时界面与其它窗口应用不一致。
- 新行为：无论窗口宽度，侧栏始终是完整侧栏（标题行 Q 标、前进后退、新建、收起；笔记/任务/搜索/设置文字标签；收藏/最近分组；页面树、拖拽与宽度手柄；200–244 可拖宽度、默认 240）。删除 `ShellMode`、断点函数与图标栏/抽屉分支；`sidebar_lane` 只由侧栏开关决定；正文左右内距恒为 48，内容列仍 720 居中并带 `min_w_0`。顶栏 40/动作 32/三键 46×32 居中与分隔线、DWM 圆角、最小窗口 720×520 全部保留。
- 验收：`cargo check --all-targets` 通过；移除断点/重排旧测试，新增 `the_windowed_shell_keeps_the_full_sidebar`（1280、900、720、600 宽下侧栏 240、内容从侧栏右缘起并占余宽、条目行宽 216、分组标签与手柄存在）；bin 串行 187 项中 186 过 / 1 既有失败（`the_rail_handle_survives_the_drag_it_started`）。待发布 0.1.99。

## 画板：节点阴影与连续圆角、大纲可编辑、画布快捷键、图标工具栏、toast 撤销键（2027-01-02，用户反馈）

- 旧行为：画板节点是平贴的圆角矩形/圆/菱形，无投影；方形为普通 13pt 圆角。工具栏全部是带中文字的按钮并常显一行提示文字。空白画布双击只清空选择；Enter/Tab 在画布无节点操作。大纲行点击只能选中，双击自由节点会调用打开页面并弹出“这个节点还没有绑定页面”；页节点标题和自由节点标签都不能在大纲内直接修改。删除页面的 toast 只有“Ctrl+Z 可撤销”文字，没有可点击按钮。
- 新行为：所有节点带两层柔和投影；方形改用超椭圆连续曲率圆角（指数 5、半径 14），圆形/菱形同样带投影。工具栏按钮只显示 16pt 图标（28×28 命中区），文字放进 hover tooltip；常显提示行与“画板”文字删除，保留左侧静态画板图标。双击空白画布在点击所在网格（被占用时最近空格）新建自由节点并直接进入标签编辑。大纲点击任一行即选中并内联编辑（自由节点改标签，绑定页节点改页面标题）；Enter 提交并新建同级、Tab 把当前节点变成前一同级的最后一个子节点、Shift+Tab 上移一级，画布聚焦时同样生效；Escape 取消编辑、失焦提交。自由节点双击改为编辑标签，绑定页节点双击仍打开页面。删除页面的 toast 增加带 undo 图标的“撤销”按钮；Ctrl+Z 保留。
- 验收：`cargo check --all-targets` 通过；`board` 过滤 13/13 通过（含 4 个新增交互测试覆盖上述流程）；新增测试单独运行均通过。未做真实窗口截图/逐像素验收；全量 bin 测试中的非 board 波动为既有全局设置竞争，另见 DELIVERY-STATUS 本轮记录。未提交、未发布。

## 侧边栏按原型重排为 A·分区（2027-01-02，用户提供 HTML 原型）

- 旧行为：侧栏默认 240pt（可拖 200–244），40pt 顶行是 Q 标、历史箭头、新建和右侧收起；笔记/任务/搜索与收藏、最近、工作区页面树全部在同一个滚动区，分组标题无分隔线，页树行 32pt 且无图标，底部只有「设置」，没有统一回收站入口。
- 新行为：仅侧栏采用原型默认 A「分区」——默认 268pt（240–328），52pt 品牌行，左侧收起开关和 `Quire` 工作区菜单，右侧历史与新建；搜索字段固定在顶部；固定「工作模式」区的笔记、任务为 32pt accent 选中行并带「今日 +N / 今日 N」徽标；分隔线下方才是可滚动内容树（收藏/最近/内容分组、28pt 页面行、中性 doc 图标或用户 emoji、标题省略、悬停三点），尾行「新建页面」；底部固定栏为回收站、设置与 Q 头像。回收站复用原笔记/任务回收站并作为独立目的地，选模式即退出回收站。原型的固定深色值改为当前主题的 elevated/bg/border/accent，保持全部主题可用；原型顶部的三方案切换器不进产品界面。页面列表继续不区分画板类型（沿用上一轮用户决定）。
- 理由：用户给出 Quiet Notes 侧边栏 HTML 原型并明确要求只改侧边栏，新参考覆盖此前 240pt/40pt 的 GPUI 侧栏尺寸；顶栏与内容区保持原样，因此侧栏品牌行 52pt 与内容顶栏 40pt 分属两列，符合「只改侧边栏」的边界。
- 验收：`cargo check --all-targets` 通过；`sidebar` 过滤 13/13 通过；新增分区布局/回收站交互与中性页面图标测试；bin 串行全量 194 通过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）。未做真实窗口截图/逐像素验收；未提交、未发布。

## 设置页改为系统设置式分组列表（2027-01-02，用户要求）

- 旧行为：设置页是「外观 / 通用 / 同步 / MCP / 快捷键 / 关于」六个横向标签页，标签页内容各自排版；外观页用 110×62 的渐变主题卡片网格和技术标签控件。同步、MCP 与关于区混用不同字号、边距和按钮形态，设置项之间主要靠空行分隔。
- 新行为：设置页去掉横向标签页、`settings_tab` 和主题卡片网格，改为最多 760pt 的居中单列、纵向滚动。按功能分成「外观、启动与快捷操作、局域网同步、MCP、键盘快捷键、数据与备份、关于」七个圆角分组卡片；每行左侧 13/20 标题与 11/16 说明，右侧对齐开关、下拉、按钮或输入框；分隔线只落在卡片内侧。主题改为右对齐下拉，当前主题带勾；主题选择后保留设置页，不再顺带关闭。搜索过滤到行级，无结果显示「没有找到匹配的设置」。原有全部设置行为、状态说明、同步设备与日志、MCP 配置/日志、备份与附件清理继续可用，且仍沿用原 debug id。设置页代码拆入独立方法与分组构建闭包，并给 Windows 二进制预留 8MB 主线程栈以避免 debug 下整页渲染栈溢出。
- 理由：用户明确要求主流桌面系统设置的分组列表风格，并排除侧边栏、横向标签与色块网格；这是对旧版设置页外观的有意重设计，不是对 Slint 旧设置的逐项复刻。
- 验收：`cargo fmt --all -- --check`、`cargo check --offline --all-targets`、`git diff --check` 通过；`settings_uses_grouped_cards_with_right_aligned_controls` 断言无页签/无网格、分组卡片同宽、开关与主题选择在行右侧、搜索只剩对应分组并能显示空状态；`theme_dropdown_stays_open_long_enough_to_pick_a_palette` 断言下拉右对齐、选项落盘、留在设置页、二次点击触发器关闭。`settings_` 3 项与 `theme_dropdown` 1 项通过；bin 全量 195 项中 190 过，4 项非设置失败经隔离复跑通过，仍余既有 `the_rail_handle_survives_the_drag_it_started`；lib 全量 84 项通过（含修正画板 squircle 测试的对角线距离断言）。隔离新库 debug 真窗 1280×800 实拍暗色/亮色主题、下拉浮层、同步与 MCP 行；真实滚轮未执行。
- 交付：功能提交 `904f295`、发布提交 `fa0c77a` 已推送；0.1.100 Release 已部署到 `C:\workshop\quire-gpui-0.1.100` 并启动接管，快捷方式与开机启动项指向新版。

## 画板改为右键菜单并收敛工具栏（2027-01-02，用户要求）

- 旧行为：画板工具栏常显画布/大纲切换、新建节点、绑定页面、三种形状、连线、虚线、箭头、打开页面与删除；节点、边和空白画布均无右键菜单。
- 新行为：工具栏只保留画布/大纲切换与新建节点。节点右键菜单承载打开页面、重命名、绑定/更换绑定页面、方形/圆形/菱形、连线与删除节点；边右键菜单承载虚线、箭头勾选与删除连线；空白画布/空白大纲右键菜单承载新建节点…与画布/大纲视图切换；大纲节点行同样可右键。菜单支持键盘导航、Esc 或点击外部关闭、焦点恢复，锁定页编辑项禁用。
- 理由：用户明确要求给 GPUI 画板增加右键菜单，并允许把部分操作从页面工具栏移入菜单；不是对 Slint 旧外观的复刻差异。
- 验收：`cargo check --offline --all-targets`、`cargo fmt --all -- --check`、`git diff --check` 通过；`board` 过滤 14/14 通过，新增 `board_right_click_menus_own_the_selection_actions` 覆盖上述菜单路径；全量 bin 196 项中 192 过，3 项既有测试波动单独复跑通过，余既有 `the_rail_handle_survives_the_drag_it_started` 失败。未做真实窗口截图验收。
- 交付：与菜单统一一起提交为 `03749eb`，随 `290d928` 发布并推送 0.1.101；见下方共享菜单条目的交付记录。

## 共享菜单收敛到紧凑档位：面板/行内边距、圆角、分隔线与图标统一（2027-01-02，用户反馈）

- 旧行为：共享菜单在历次间距 token 化后变成面板内边距 8、行内边距 12、面板与行同为 8pt 圆角、0.5pt 分隔线上下各 8（16.5 高），面板还有 1pt 边框再叠投影；缩略菜单沿用 224/256pt 固定宽。结果五项的笔记/任务菜单、页面菜单、块菜单等看起来像横向卡片，行文字右侧大片留白，分隔线/图标列/面板边缘是几套不同缩进，8/8 的圆角不嵌套；勾选在画板、图片宽度、块颜色里是 14pt 强调色，任务清单颜色与设置主题下拉直接用文本 `✓`，清单菜单色点是文本 `●`，整理器“转为任务/标记完成”前导图标用纯勾 `todo-check`，与轮廓类图标轻重不一；普通操作行也固定预留 16pt 勾选槽。
- 新行为：共享菜单回到 Quiet.md 当前 `menu.rs`/`design/mod.rs` 的浮层规格：面板圆角 10、内边距 4、行高 32、行内边距 8、行圆角 8、14/20 字、16pt 图标；0.5pt 分隔线上下各 4（8.5 高），左右再缩 8（连同面板 4 共 12），与图标列左缘对齐；面板去掉 1pt 边框，改为 0.5pt ring 叠柔和投影（`menu_shadow`）。宽度改按档位收窄：侧栏固定菜单、笔记/任务右键、排序、任务清单及其颜色、画板右键、块菜单及颜色、页面右键、加号菜单、设置主题下拉统一 176pt；文档主菜单、斜杠/@、复制/导出短子菜单 224–176pt；页面设置/视图子菜单保留 288pt。普通操作行不再预留勾选槽，选择行保留 16pt 勾选槽；所有菜单勾选统一为 16pt 前景色 `todo-check` 图标，组织器任务相关前导图标改用 `todo`；块颜色与清单颜色统一 14pt 圆点（背景色圆点带描边）；设置主题下拉复用共享 `menu_panel`/`menu_row`。
- 理由：用户 2027-01-02 反馈 GPUI 的实际菜单“像悬浮卡片而不是菜单”，并转述另一 AI 的五点意见（面板偏宽、右侧留白、圆角不嵌套、缩进不咬合、图标轻重不一）。核对 Quiet 当前源码后确认这些确为共享菜单在 token 化后的偏离。关于“按最长项自适应宽度”：Quiet 明确 `menu_w` 按档位固定（224/256/288，从不按内容），本轮采用 176/224/288 的紧凑固定档位而**不做逐项测量自适应**——既消除卡片感和右侧大片留白，也避免切换语言、长页面标题或动态列表时菜单宽度跳动；若坚持逐项自适应可在此基础上改。本轮同时改了菜单“浅色 8% 黑 ring / 深色 14% 白 ring 0.5pt”的描边来源，是 Quiet 当前浮层的表现，不是新增装饰。
- 已知边界：数据库单元格里的旧内联下拉（`db-choice` / `db-relation` / `db-files` / `db-timeline-*` / 筛选、格式与关联配置，11px 字、`min_w 132–180`、`p5/gap2/r6`、文本 `☑/□`）尚未纳入共享菜单体系，仍是另一套视觉；其余弹窗（搜索面板、命令面板、版本历史、设置页）是对话框/浮层而非菜单，本轮未动。
- 验收：`cargo check --all-targets` 通过（无新增警告）；`cargo fmt --all -- --check` 通过；`menu` 过滤 14/14 通过（覆盖页面右键、块菜单/颜色、文档菜单/子菜单、排序、任务清单、画板右键、斜杠菜单、加号菜单）；bin 串行全量 196 项中 195 通过、1 失败，唯一失败 `the_rail_handle_survives_the_drag_it_started`（项目此前记录中的既有失败，与菜单无关）。并行全量会受既有全局 `ui_scale` 与同步端口 10048 竞争影响（本轮并行 7 失败，菜单过滤单跑全通过）。未做真实窗口截图/鼠标验收，未访问真实用户库。
- 交付：功能提交 `03749eb`、发布提交 `290d928` 已推送；0.1.101 Release 已部署到 `C:\workshop\quire-gpui-0.1.101` 并启动接管（PID 23736，窗口标题 `quire-gpui-0.1.101`），快捷方式与开机启动项指向新版。

## 界面缩放只放大主面板，侧边栏保持原尺寸；画板矩形节点不再重叠（2027-01-02，用户反馈）

- 旧行为：设置里的“界面缩放”是进程级全局 `ui_scale`，侧边栏的宽度、按钮、字体和行高与主面板一起放大；画板矩形节点的超椭圆表面在 canvas 闭包里把已经乘过缩放的 bounds 尺寸当设计像素又调用 `ui_scale::px()`，100% 时两因子抵消，调到 150%/175% 时描边与填充按“缩放²”绘制、超出 176×72 的布局盒并压到相邻网格上，看起来是节点重叠。
- 新行为：界面缩放只作用于侧边栏右侧的主面板（文档、画板、笔记/任务、设置、内容顶栏、工具栏、菜单与浮层）；左侧栏按 1.0 版式绘制并保持自身宽度（默认 268pt、52pt 品牌行、28pt 控件、12.5pt 行字），只重排主面板；侧栏拖动、折叠动画、tooltip 与页树拖拽预览使用所属比例或原始窗口像素，不随主面板缩放漂移。画板矩形表面改由 `board::rect_surface_outline(rect, zoom, border_width)` 一次换算到窗口逻辑像素，canvas 用 `gpui::px` 落点；175% 下节点 176×72 变为 308×126，水平间距保持 60×1.75，不再重叠。
- 理由：用户明确要求参照主流软件，缩放只放大笔记/文档主面板而不放大侧边栏；画板节点重叠是旧实现把已缩放的 bounds 再乘一次缩放的缺陷，不是设计取舍。
- 验收：`cargo fmt --all -- --check`、`cargo check --offline --all-targets`、`git diff --check` 通过；lib 86 项全过；bin 串行 197 过 / 1 失败（既有 `the_rail_handle_survives_the_drag_it_started`）；新增 `zoom_scales_the_main_panel_and_keeps_board_nodes_in_their_cells`（200% 四节点不重叠、尺寸×缩放、侧栏不缩放、主面板顶栏随缩放）、`sidebar_resize_tracks_raw_window_pixels_at_content_zoom`（150% 下按原始窗口像素拖动）与 `a_zoomed_rectangle_surface_fills_its_layout_box_exactly_once`；`zoom` 4/4、`board` 15/15；改写 `the_content_navigation_bar_follows_the_ui_scale` 为侧栏 1.0 + 主面板顶栏 150% 为 60pt。隔离新库 debug 真窗 1280×800、175% 实拍（`.scratch/board-zoom-175.png`）确认侧栏 268px、主面板顶栏与画板节点按比例放大且相邻矩形间留出正常间距。
- 交付：功能提交 `4cdbf75`、发布提交 `45ce58b` 已推送至 `origin/main`；0.1.102 Release 通过 PerMonitorV2 manifest 检查并部署到 `C:\workshop\quire-gpui-0.1.102\quire-gpui-0.1.102.exe`（SHA-256 `4D6E1E3E0B78EC2DCD94D53AAF291E41468CECCE1D3616F2CA9E78282DC25B95`），快捷方式与 HKCU Run 指向新版，已启动 PID 42692，旧 0.1.101 实例退出。

## 设置 tab 移入侧边栏、单分组渲染；同步设备簿自动去重与限高（2027-01-02，用户反馈）

- 旧行为：设置页是单页纵向滚动、七个分组卡片一次全部构建（含每台设备一行两个按钮的同步设备列表与全部同步日志）；设置打开时侧边栏仍照常渲染工作模式行、收藏/最近与整棵页面树。同步设备簿只靠 core 的 TTL（未配对 1 天、配对行 14 天）淘汰：同一台机器每次重装/重新配对都会留下新 id 的旧行（同 IP 不同 id），两周内反复安装的设备把「已发现的设备」撑得很长；自动同步关闭时 tick 的清理路径整段跳过，死行只能等手动按钮。`sync_auto_tick` 每 40ms 的泵里固定解析两遍设备簿 JSON。侧边栏有三个触发同一个「新建页面/新建画板」菜单的入口：头部 plus、「内容」标题行尾 plus、树尾「新建页面」整行。
- 新行为：设置打开时侧边栏整体切换为设置导航——七个 tab（外观 / 启动与快捷操作 / 局域网同步 / MCP / 快捷键 / 数据与备份 / 关于），复用工作模式行的样式与 accent 选中条，头部保留收起按钮，底栏为「返回工作区 · Esc」与版本号；内容列一次只构建当前 tab 的分组，搜索时仍跨全部 tab 过滤（不切换 tab），清空搜索回到当前 tab。tab 选择持久化为 `gpui.settings-tab`，重开设置恢复。设置打开时页面树/收藏/最近行与 PageForest 完全不构建。同步设备簿写入路径统一过 `sync_compact_book`：同地址（IP+端口）只保留最新一行、上限 64 行（保留最新），无地址的手填行不受影响；启动修复与自动同步的对账轮都走同一条压缩路径，tick 里的簿清理从 40ms 一次降到每轮对账一次、单次解析。同步 tab 的设备行最多渲染最近 30 台，超出部分由页脚说明行交代。侧边栏删除头部 plus 与「内容」标题行尾 plus，只保留树尾带文字的「新建页面」行（外加工作区右键菜单入口）。`settings_row` 的元素 id 改为可拼接，设备行 id 带 peer id，不再同 id 复用。
- 理由：用户报告设置页卡顿，并指出同步设备列表堆积大量废弃对象；明确要求设置分 tab 且 tab 显示在侧边栏（侧边栏不再显示笔记/任务/文档），并要求清理侧边栏重复按钮。这是对 2027-01-02「分组列表、排除侧边栏」决策的又一次用户转向：单页分组改为侧边栏 tab，分组卡片与行样式不变。
- 验收：`cargo check --offline --all-targets` 通过（无新增警告）；lib 87 项全过（新增 `the_book_stays_one_row_per_address_and_capped`：同地址两代合并为一行最新、64 行上限淘汰最旧、手填行保留；`the_book_never_holds_this_device` 继续通过）；`settings` 过滤 4/4、`sync` 过滤 5/5；重写 `settings_tabs_live_in_the_sidebar_and_one_group_builds_at_a_time`：设置打开时侧边栏出现七个 tab、未激活分组卡片从未被绘制（含第二窗口以干净 debug-map 验证 tab 持久化与单分组构建）、tab 点击落盘、跨 tab 搜索、空状态与「返回工作区」；`a_board_is_created_as_a_page_from_the_workspace_add_menu` 改从树尾「新建页面」行打开同一菜单。测试发现并绕开 vendored gpui 的 `Frame::clear()` 不清 `debug_bounds` 导致的跨帧陈旧条目（负向断言只对从未绘制过的选择器成立）。真实用户库未读取、未写入；bin 全量结果见 DELIVERY-STATUS 本轮条目。
- 交付：未提交、未发布（按 AGENTS.md 默认边界，待用户验收后另行安排）。
