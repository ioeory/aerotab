import { i18n } from './i18n.svelte';
export const fileMessages = {
  title: ['文件', 'Files'], add: ['新建标签', 'New tab'], close: ['关闭标签', 'Close tab'], local: ['本地计算机', 'Local computer'], pick: ['选择端点', 'Choose endpoint'], left: ['左侧文件', 'Left files'], right: ['右侧文件', 'Right files'],   conflict: ['目标已存在，覆盖 {path}？取消将跳过。', 'Destination exists. Overwrite {path}? Cancel to skip.'],
  partial: ['失败或取消后会保留不完整目标；重试时自动从断点续传。', 'Partial destinations are kept after failure or cancel; retry resumes from the breakpoint.'],
  resuming: ['从断点续传 {path}', 'Resuming {path} from breakpoint'],
  interrupted: ['重启后任务已中断；请重新连接端点后显式重试。', 'Interrupted after restart; reconnect endpoints before explicitly retrying.'],
  canceling: ['正在停止，等待执行器结束', 'Stopping; waiting for executor'],
  unsupported: ['不传输符号链接或特殊文件', 'Symbolic links and special files are not transferred'],
  mode: ['传输方式', 'Transfer mode'],
  relay: ['通过本机中继', 'Relay through this computer'],
  direct: ['远端直传（需要授权）', 'Remote direct (requires consent)'],
  upload: ['上传', 'Upload'],
  download: ['下载', 'Download'],
  retry: ['重试', 'Retry'],
} as const;
export function fileMessage(key: keyof typeof fileMessages, path = ''): string { return fileMessages[key][i18n.resolvedLocale === 'zh-CN' ? 0 : 1].replace('{path}', path); }
