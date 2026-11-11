# ADR-002：跨端同步不合并模板种子页

日期：2026-11-08。状态：**已实施**（GPUI 侧入站过滤；Android 导出未改）。

## 背景

两端对模板页是否进同步快照的约定不一致：

- GPUI：`sync_export` 排除 `page.template` 的页面，落库时 `replace_all` 用本机种子重建（`src/session.rs:3796` 起）。
- Android：`sync_export` 导出全部页面，包含该设备自己的 5 条种子模板（`quire-compose/rust/src/sync.rs:1258` 起）。

2026-11-08 平板首次接入时，每轮合并都在批量写入处失败：`storage sql error: UNIQUE constraint failed: pages.id`。远端模板与本地种子同 id、同标题，合并层接受了远端行，`replace_all` 又挂上本机种子，主键相撞。

## 决定

GPUI 在 `sync_apply_remote` 入口丢弃远端快照里的模板页、这些页面上的块，以及父引用指向模板页的行（`src/session.rs:3958-3980`）。模板始终由本机的 `replace_all` 重建，不参与三方合并。

同时在 `normalize_page_tree` / `normalize_block_tree` 之后按存活页集合过滤一次块（`src/session.rs:4178-4182`），修掉“shadow 判页已删除、块却留着”的级联缺口。

## 备选与不选的理由

- **改 Android 导出，去掉模板页**：语义上更干净，但属于另一项目的改动，且旧版 Android 客户端仍会发模板页；GPUI 这侧的过滤必须存在才能兼容存量设备。
- **合并层按标题/内容去重模板页**：模板标题可被用户改，内容也是可编辑的用户资产，按内容判等不可靠。
- **让模板参与合并并接受远端覆盖**：会把“每台设备自己的出厂种子”变成跨端共享行，任何一端删模板都会影响另一端，且手机端没有模板 UI，无权决定这些行。

## 后果

- 手机端导出里的 5 条空种子模板会被本端丢弃；手机自己的 `replace_all` 换代时也会丢掉它们（手机不展示模板，用户不可见）。
- GPUI 侧 5 条模板始终是本机种子，与合并无关。
- 回归测试：`session::tests::a_peer_that_sends_its_seed_templates_does_not_collide_with_ours`；控制副本（守卫改 `if false &&`）能复现线上逐字相同的 `UNIQUE constraint failed: pages.id`。
- 若将来 Android 也支持模板选择器，需要重新评估：届时模板成为用户内容，应改为“按 device seed 标记 / 不参与同步”的显式协议，而不是靠入站过滤。
