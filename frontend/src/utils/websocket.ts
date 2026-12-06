/**
 * WebSocket 客户端
 * 单例模式管理 WebSocket 连接，提供事件订阅机制
 */

import { getWebAuthAccessToken } from '@/api/client'
import type {
  WsClientMessage,
  WsServerMessage,
  WsServerSnapshot,
  DownloadEvent,
  FolderEvent,
  UploadEvent,
  TransferEvent,
  BackupEvent,
  CloudDlEvent,
  AccountEvent,
  BudgetEvent,
  TimestampedEvent,
} from '@/types/events'

// 连接状态
export type ConnectionState = 'disconnected' | 'connecting' | 'connected'

// 事件回调类型
type DownloadEventCallback = (event: DownloadEvent) => void
type FolderEventCallback = (event: FolderEvent) => void
type UploadEventCallback = (event: UploadEvent) => void
type TransferEventCallback = (event: TransferEvent) => void
type BackupEventCallback = (event: BackupEvent) => void
type CloudDlEventCallback = (event: CloudDlEvent) => void
type AccountEventCallback = (event: AccountEvent) => void
type BudgetEventCallback = (event: BudgetEvent) => void
type SnapshotCallback = (snapshot: WsServerSnapshot) => void
type ConnectionStateCallback = (state: ConnectionState) => void

// 重连配置
const RECONNECT_DELAYS = [1000, 2000, 4000, 8000, 16000, 30000] // 指数退避
const HEARTBEAT_INTERVAL = 30000 // 30秒心跳
const HEARTBEAT_TIMEOUT = 60000 // 60秒超时

class WebSocketClient {
  private static instance: WebSocketClient | null = null

  private ws: WebSocket | null = null
  private connectionState: ConnectionState = 'disconnected'
  private reconnectAttempt = 0
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null
  private lastPongTime = 0

  // 事件订阅者
  private downloadListeners: Set<DownloadEventCallback> = new Set()
  private folderListeners: Set<FolderEventCallback> = new Set()
  private uploadListeners: Set<UploadEventCallback> = new Set()
  private transferListeners: Set<TransferEventCallback> = new Set()
  private backupListeners: Set<BackupEventCallback> = new Set()
  private cloudDlListeners: Set<CloudDlEventCallback> = new Set()
  private accountListeners: Set<AccountEventCallback> = new Set()
  private budgetListeners: Set<BudgetEventCallback> = new Set()
  private snapshotListeners: Set<SnapshotCallback> = new Set()
  /** 等待 state 回复的查询：id → resolve */
  private pendingQueries: Map<number, (data: any) => void> = new Map()
  private querySeq = 0
  private connectionStateListeners: Set<ConnectionStateCallback> = new Set()

  // 连接 ID
  private connectionId: string | null = null

  // 🔥 当前订阅集合
  private currentSubscriptions: Set<string> = new Set()

  private constructor() {
    // 私有构造函数，强制使用单例
  }

  /**
   * 获取单例实例
   */
  public static getInstance(): WebSocketClient {
    if (!WebSocketClient.instance) {
      WebSocketClient.instance = new WebSocketClient()
    }
    return WebSocketClient.instance
  }

  /**
   * 获取 WebSocket URL
   */
  private getWsUrl(): string {
    const isDev = import.meta.env?.DEV ?? false
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:'
    const host = window.location.host
    // 开发环境走 Vite 代理 /ws -> 8080；生产环境同域直连
    const path = isDev ? '/ws/api/v1/ws' : '/api/v1/ws'
    // 浏览器 WebSocket 无法设置 Authorization 头，Web 认证令牌放在查询参数里；
    // 每次连接/重连都重新读取，拿到 HTTP 请求刷新后的最新令牌
    const token = getWebAuthAccessToken()
    const query = token ? `?access_token=${encodeURIComponent(token)}` : ''
    return `${protocol}//${host}${path}${query}`
  }

  /**
   * 连接 WebSocket
   */
  public connect(): void {
    if (this.connectionState !== 'disconnected') {
      return
    }

    this.setConnectionState('connecting')
    const url = this.getWsUrl()
    // 日志里不打印令牌

    try {
      this.ws = new WebSocket(url)
      this.setupEventHandlers()
    } catch (error) {
      this.scheduleReconnect()
    }
  }

  /**
   * 断开连接
   */
  public disconnect(): void {
    this.stopHeartbeat()
    this.cancelReconnect()

    if (this.ws) {
      this.ws.close(1000, 'Client disconnect')
      this.ws = null
    }

    this.setConnectionState('disconnected')
  }

  /**
   * 设置连接状态
   */
  private setConnectionState(state: ConnectionState): void {
    if (this.connectionState !== state) {
      this.connectionState = state
      this.connectionStateListeners.forEach((cb) => cb(state))
    }
  }

  /**
   * 设置 WebSocket 事件处理器
   */
  private setupEventHandlers(): void {
    if (!this.ws) return

    this.ws.onopen = () => {
      this.reconnectAttempt = 0
      this.setConnectionState('connected')
      this.startHeartbeat()

      // 🔥 连接成功后自动恢复订阅
      if (this.currentSubscriptions.size > 0) {
        const subscriptions = Array.from(this.currentSubscriptions)
        this.send({
          type: 'subscribe',
          subscriptions,
        })
      }
    }

    this.ws.onclose = (event) => {
      this.stopHeartbeat()
      this.setConnectionState('disconnected')

      // 非正常关闭时自动重连
      if (event.code !== 1000) {
        this.scheduleReconnect()
      }
    }

    this.ws.onerror = (error) => {
    }

    this.ws.onmessage = (event) => {
      this.handleMessage(event.data)
    }
  }

  /**
   * 处理收到的消息
   */
  private handleMessage(data: string): void {
    try {
      const message = JSON.parse(data) as WsServerMessage

      switch (message.type) {
        case 'connected':
          this.connectionId = message.connection_id
          break

        case 'pong':
          this.lastPongTime = Date.now()
          break

        case 'event':
          this.dispatchEvent(message as any)
          break

        case 'event_batch':
          message.events.forEach((e) => this.dispatchEvent(e))
          break

        case 'snapshot':
          this.snapshotListeners.forEach((cb) => cb(message))
          break

        case 'error':
          break

        case 'subscribe_success':
          break

        case 'unsubscribe_success':
          break

        default:
          if (message.type === 'state') {
            this.pendingQueries.get(message.id)?.(message.data)
            this.pendingQueries.delete(message.id)
          }
      }
    } catch (error) {
    }
  }

  /**
   * 分发事件到订阅者
   */
  private dispatchEvent(event: TimestampedEvent): void {
    const { category } = event

    // 🔥 记录接收到的事件
    // 后端事件 payload 是内部 tag 枚举，判别字段为 `type`（如 diff_detected /
    // item_progress / progress），此前误读 `event_type` 导致日志恒为 undefined。

    switch (category) {
      case 'download':
        this.downloadListeners.forEach((cb) => cb(event.event as DownloadEvent))
        break
      case 'folder':
        this.folderListeners.forEach((cb) => cb(event.event as FolderEvent))
        break
      case 'upload':
        this.uploadListeners.forEach((cb) => cb(event.event as UploadEvent))
        break
      case 'transfer':
        this.transferListeners.forEach((cb) => cb(event.event as TransferEvent))
        break
      case 'backup':
        this.backupListeners.forEach((cb) => cb(event.event as BackupEvent))
        break
      case 'cloud_dl':
        this.cloudDlListeners.forEach((cb) => cb(event.event as CloudDlEvent))
        break
      case 'account':
        this.accountListeners.forEach((cb) => cb(event.event as AccountEvent))
        break
      case 'budget':
        // 多账号资源配额事件。
        // 订阅方：仅 BudgetPanel.vue 通过 stores/budget.ts 订阅。
        this.budgetListeners.forEach((cb) => cb(event.event as BudgetEvent))
        break
      case 'share_sync':
        document.dispatchEvent(
            new CustomEvent('baidu-netdisk:share-sync', { detail: event.event })
        )
        break
      default:
    }
  }

  /**
   * 发送消息
   */
  private send(message: WsClientMessage): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(message))
    }
  }

  /**
   * 启动心跳
   */
  private startHeartbeat(): void {
    this.stopHeartbeat()
    this.lastPongTime = Date.now()

    this.heartbeatTimer = setInterval(() => {
      // 检查超时
      if (Date.now() - this.lastPongTime > HEARTBEAT_TIMEOUT) {
        this.ws?.close(4000, 'Heartbeat timeout')
        return
      }

      // 发送心跳
      this.send({
        type: 'ping',
        timestamp: Date.now(),
      })
    }, HEARTBEAT_INTERVAL)
  }

  /**
   * 停止心跳
   */
  private stopHeartbeat(): void {
    if (this.heartbeatTimer) {
      clearInterval(this.heartbeatTimer)
      this.heartbeatTimer = null
    }
  }

  /**
   * 安排重连
   */
  private scheduleReconnect(): void {
    this.cancelReconnect()

    const delay = RECONNECT_DELAYS[Math.min(this.reconnectAttempt, RECONNECT_DELAYS.length - 1)]
    this.reconnectAttempt++


    this.reconnectTimer = setTimeout(() => {
      this.connect()
    }, delay)
  }

  /**
   * 取消重连
   */
  private cancelReconnect(): void {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer)
      this.reconnectTimer = null
    }
  }

  // ============ 订阅方法 ============

  /**
   * 订阅下载事件
   */
  public onDownloadEvent(callback: DownloadEventCallback): () => void {
    this.downloadListeners.add(callback)
    return () => this.downloadListeners.delete(callback)
  }

  /**
   * 订阅文件夹事件
   */
  public onFolderEvent(callback: FolderEventCallback): () => void {
    this.folderListeners.add(callback)
    return () => this.folderListeners.delete(callback)
  }

  /**
   * 订阅上传事件
   */
  public onUploadEvent(callback: UploadEventCallback): () => void {
    this.uploadListeners.add(callback)
    return () => this.uploadListeners.delete(callback)
  }

  /**
   * 订阅转存事件
   */
  public onTransferEvent(callback: TransferEventCallback): () => void {
    this.transferListeners.add(callback)
    return () => this.transferListeners.delete(callback)
  }

  /**
   * 订阅备份事件
   */
  public onBackupEvent(callback: BackupEventCallback): () => void {
    this.backupListeners.add(callback)
    return () => this.backupListeners.delete(callback)
  }

  /**
   * 订阅分享同步事件
   */
  public onShareSyncEvent(callback: (event: any) => void): () => void {
    const handler = (ev: any) => callback(ev)
    document.addEventListener('baidu-netdisk:share-sync', handler as EventListener)
    return () => document.removeEventListener('baidu-netdisk:share-sync', handler as EventListener)
  }

  /**
   * 订阅离线下载事件
   */
  public onCloudDlEvent(callback: CloudDlEventCallback): () => void {
    this.cloudDlListeners.add(callback)
    return () => this.cloudDlListeners.delete(callback)
  }

  /**
   * 订阅账号事件
   *
   * 后端事件：
   * - `AccountEvent::Switched` → `{ event_type: 'switched', new_active_uid }`
   * - `AccountEvent::ListChanged` → `{ event_type: 'list_changed', accounts, active_uid }`
   *
   * 订阅名（服务端）应为 `account:*`；调用方需自行 `subscribe(['account:*'])`。
   */
  public onAccountEvent(callback: AccountEventCallback): () => void {
    this.accountListeners.add(callback)
    return () => this.accountListeners.delete(callback)
  }

  /**
   * 通过 ws 查询一次状态（原来走 HTTP 轮询的接口）：发 `{type:'query', id, topic}`，
   * 等服务端回 `{type:'state', id, topic, data}`。没连上时先连，5 秒连不上或 10 秒没回复就报错。
   */
  public async query<T>(topic: string): Promise<T> {
    if (!this.isConnected()) {
      this.connect()
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => { off(); reject(new Error('WebSocket 未连接')) }, 5000)
        const off = this.onConnectionStateChange((state) => {
          if (state === 'connected') { clearTimeout(timer); off(); resolve() }
        })
      })
    }
    const id = ++this.querySeq
    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => { this.pendingQueries.delete(id); reject(new Error('查询超时')) }, 10000)
      this.pendingQueries.set(id, (data) => { clearTimeout(timer); resolve(data as T) })
      this.send({ type: 'query', id, topic })
    })
  }

  /**
   * 订阅多账号配额事件。
   *
   * 订阅名（服务端）应为 `budget:*`；调用方需自行 `subscribe(['budget:*'])`。
   * 订阅者：仅设置页「多账号资源配额」Tab 订阅，其他页面默认不订阅。
   */
  public onBudgetEvent(callback: BudgetEventCallback): () => void {
    this.budgetListeners.add(callback)
    return () => this.budgetListeners.delete(callback)
  }

  /**
   * 订阅状态快照
   *
   * 仅在客户端主动 `requestSnapshot()` 后服务端下发；
   * 多账号场景下 accounts/active_uid/readonly_mode 均随快照下发，
   * 订阅者可据此一次性同步 store 状态。
   */
  public onSnapshot(callback: SnapshotCallback): () => void {
    this.snapshotListeners.add(callback)
    return () => this.snapshotListeners.delete(callback)
  }

  /**
   * 订阅连接状态变化
   */
  public onConnectionStateChange(callback: ConnectionStateCallback): () => void {
    this.connectionStateListeners.add(callback)
    // 立即通知当前状态
    callback(this.connectionState)
    return () => this.connectionStateListeners.delete(callback)
  }

  /**
   * 请求状态快照
   */
  public requestSnapshot(): void {
    this.send({ type: 'request_snapshot' })
  }

  // ============ 🔥 服务端订阅管理 ============

  /**
   * 订阅事件
   *
   * 订阅名称格式：
   * - `download:file` - 文件下载事件
   * - `download:folder` - 文件夹下载事件
   * - `download:{group_id}` - 文件夹子任务事件（group_id 为文件夹任务 ID）
   * - `upload:*` - 所有上传事件
   * - `transfer:*` - 所有转存事件
   */
  public subscribe(subscriptions: string[]): void {
    subscriptions.forEach(sub => this.currentSubscriptions.add(sub))
    if (this.isConnected()) {
      this.send({
        type: 'subscribe',
        subscriptions,
      })
    }
  }

  /**
   * 取消订阅
   */
  public unsubscribe(subscriptions: string[]): void {
    subscriptions.forEach(sub => this.currentSubscriptions.delete(sub))
    if (this.isConnected()) {
      this.send({
        type: 'unsubscribe',
        subscriptions,
      })
    }
  }

  /**
   * 获取当前订阅列表
   */
  public getSubscriptions(): string[] {
    return Array.from(this.currentSubscriptions)
  }

  /**
   * 获取当前连接状态
   */
  public getConnectionState(): ConnectionState {
    return this.connectionState
  }

  /**
   * 是否已连接
   */
  public isConnected(): boolean {
    return this.connectionState === 'connected'
  }
}

// 导出单例获取方法
export function getWebSocketClient(): WebSocketClient {
  return WebSocketClient.getInstance()
}

// 导出便捷方法
export function connectWebSocket(): void {
  getWebSocketClient().connect()
}

export function disconnectWebSocket(): void {
  getWebSocketClient().disconnect()
}
