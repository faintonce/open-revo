> [!IMPORTANT]
> **目标分支提醒 / Base Branch Notice**
> 请确认上方 PR 的目标分支（**base**）选择的是 **`dev`**，而不是 `main`！
> （`main` 仅用于正式版本发布，日常开发与社区 PR 统一合入 `dev`。）

## 变更说明 (Description)

<!-- 简要描述本次 PR 解决的问题或新增的功能 -->

关联 Issue（如有）：`Closes #`

## 自检清单 (Checklist)

- [ ] PR 目标分支已选择为 `dev`
- [ ] 业务代码中无裸 EC 寄存器地址硬编码（硬件地址与掩码统一登记在 `src-tauri/config/ec_registry.json`）
- [ ] 已通过本地编译 / 检查（如 `cargo check`、`tsc --noEmit` ）
- [ ] 如涉及实机硬件行为变更，已附上测试机型与验证结果
