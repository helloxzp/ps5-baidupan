import { createApiClient } from './client'

// 错误由调用方处理（不支持时回退为展示路径），不弹全局错误提示
const apiClient = createApiClient({ timeout: 10000, showErrorMessage: false })

/// 打开本地文件夹能力
export interface OpenFolderCapability {
  /** 是否可直接唤起系统文件管理器（后端在桌面系统上运行且浏览器在本机访问） */
  supported: boolean
  /** 不支持时的原因 */
  reason?: string
}

let capabilityPromise: Promise<OpenFolderCapability> | null = null

/**
 * 查询能否直接打开本地文件夹（结果在页面生命周期内缓存；请求失败视为不支持且下次重试）
 */
export function getOpenFolderCapability(): Promise<OpenFolderCapability> {
  if (!capabilityPromise) {
    capabilityPromise = (apiClient.get('/system/open-folder') as Promise<OpenFolderCapability>)
        .catch((error: Error) => {
          capabilityPromise = null
          return { supported: false, reason: error.message }
        })
  }
  return capabilityPromise
}

/**
 * 在运行后端的电脑上用系统文件管理器打开路径（文件则打开所在目录并选中）
 */
export async function openLocalFolder(path: string): Promise<void> {
  await apiClient.post('/system/open-folder', { path })
}

/// 清除日志结果
export interface ClearLogsResult {
  /** 删除的旧日志文件数 */
  removed: number
  /** 清空的正在写入的日志文件数 */
  truncated: number
}

/**
 * 清除日志：删除旧日志文件，清空正在写入的日志
 */
export async function clearLogs(): Promise<ClearLogsResult> {
  return (await apiClient.post('/system/logs/clear')) as ClearLogsResult
}

/**
 * 停止运行：后端优雅关闭后退出进程
 */
export async function shutdownServer(): Promise<void> {
  await apiClient.post('/system/shutdown')
}

/// 日志占用情况
export interface LogsInfo {
  /** 日志文件数 */
  files: number
  /** 总大小（字节） */
  total_bytes: number
}

/**
 * 查询日志文件数和总大小
 */
export async function getLogsInfo(): Promise<LogsInfo> {
  return (await apiClient.get('/system/logs')) as LogsInfo
}
