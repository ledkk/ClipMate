//! 应用动作（Action）定义。
//!
//! 快捷键**绝不**在界面上明文展示，全部通过 GPUI 动作系统 + KeyBinding
//! 绑定并在 `.on_action()` 中处理。

gpui_kit::actions!(
    clipmate,
    [
        /// 向下移动选中项。
        SelectNext,
        /// 向上移动选中项。
        SelectPrev,
        /// 粘贴当前选中项。
        Confirm,
        /// 关闭面板 / 从设置返回主面板。
        Dismiss,
        /// 打开设置页。
        OpenSettings,
        /// 固定 / 取消固定当前项。
        TogglePin,
        /// 删除当前项。
        DeleteSelected,
        /// 清空历史（保留固定项）。
        ClearHistory,
        /// 预览向上翻页（按住 ⌥ 时）。
        PreviewScrollPageUp,
        /// 预览向下翻页（按住 ⌥ 时）。
        PreviewScrollPageDown,
        /// 预览跳到顶部（按住 ⌥ 时）。
        PreviewScrollTop,
        /// 预览跳到底部（按住 ⌥ 时）。
        PreviewScrollBottom,
        /// 类型筛选：全部。
        FilterAll,
        /// 类型筛选：文本。
        FilterText,
        /// 类型筛选：图片。
        FilterImage,
        /// 类型筛选：代码。
        FilterCode,
        /// 类型筛选：链接。
        FilterLink,
        // ⌘1~9 快速粘贴最近 N 条。
        QuickPaste1,
        QuickPaste2,
        QuickPaste3,
        QuickPaste4,
        QuickPaste5,
        QuickPaste6,
        QuickPaste7,
        QuickPaste8,
        QuickPaste9,
    ]
);
