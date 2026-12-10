import axios from 'axios'
import { getWebSocketClient } from '@/utils/websocket'
import type { ApiResponse, FileEntry, ListDirectoryResponse, SortField, SortOrder } from './filesystem'

const WEB_AUTH_ACCESS_TOKEN_KEY = 'web_auth_access_token'

const apiClient = axios.create({
    baseURL: '/api/v1',
    timeout: 30000,
})

/**
 * 「系统目录」范围：接口带上 all=true，可访问整个文件系统；默认只能访问下载目录。
 * 不留全局开关：每次调用都用 withScope 指明范围（本地文件页按模式、文件浏览弹窗固定 all），两边不会串。
 * 拦截器是同步的，范围在发请求的那一刻就读走了，fn 里 await 之后再发的请求不算。
 */
let scopeAll = false
export function withScope<T>(all: boolean, fn: () => T): T {
    scopeAll = all
    try {
        return fn()
    } finally {
        scopeAll = false
    }
}

apiClient.interceptors.request.use(
    (config) => {
        const token = localStorage.getItem(WEB_AUTH_ACCESS_TOKEN_KEY)
        if (token) {
            config.headers.Authorization = `Bearer ${token}`
        }
        if (scopeAll) {
            config.params = { ...config.params, all: true }
        }
        return config
    },
    (error) => Promise.reject(error),
    { synchronous: true },
)

export type { FileEntry, ListDirectoryResponse, SortField, SortOrder }

export interface DeleteLocalFilesData {
    deleted_count: number
    failed_paths: string[]
}

export interface Volume {
    path: string
    free_bytes: number
    total_bytes: number
}

/** 系统目录的磁盘：/data 和已挂载的外接盘 /mnt/usbN、/mnt/extN */
export async function listVolumes(): Promise<Volume[]> {
    const response = await apiClient.get<ApiResponse<Volume[]>>('/local-files/volumes')
    return response.data.data || []
}

export async function listLocalFiles(
    path: string = '',
    page: number = 0,
    pageSize: number = 100,
    sortField: SortField = 'name',
    sortOrder: SortOrder = 'asc'
): Promise<ListDirectoryResponse> {
    const response = await apiClient.get<ApiResponse<ListDirectoryResponse>>('/local-files', {
        params: { path, page, page_size: pageSize, sort_field: sortField, sort_order: sortOrder }
    })

    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '获取本地文件列表失败')
    }

    return response.data.data
}

export async function deleteLocalFiles(paths: string[]): Promise<DeleteLocalFilesData> {
    const response = await apiClient.post<ApiResponse<DeleteLocalFilesData>>('/local-files/delete', {
        paths
    })

    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '删除本地文件失败')
    }

    return response.data.data
}

// ===== 一键解压（PS5 版） =====

export interface ArchiveJob {
    id: string
    archive: string
    /** running / done / failed / cancelled */
    status: string
    dest: string | null
    error: string | null
    /** password_required / wrong_password / no_space / ... */
    error_code: string | null
    done_bytes: number
    total_bytes: number
}

/** zip / 7z / 7z.001 / rar；rar 分卷只认第一卷 */
export function isArchiveName(name: string): boolean {
    const n = name.toLowerCase()
    const part = n.match(/\.part(\d+)\.rar$/)
    if (part) return Number(part[1]) === 1
    return /\.(zip|7z|7z\.001|rar)$/.test(n)
}

/** destDir 不填 = 压缩包所在目录；folder 不填 = 压缩包名去掉扩展名；重名时后端自动加 " (2)" */
export async function startExtract(path: string, password?: string, destDir?: string, folder?: string): Promise<string> {
    const response = await apiClient.post<ApiResponse<string>>('/archive/extract', { path, password, dest_dir: destDir, folder })
    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '解压失败')
    }
    return response.data.data
}

// 任务列表走 ws 查询（轮询频繁，不再每次发 HTTP 请求）；非 PS5 版没有的主题回 null
export async function listArchiveJobs(): Promise<ArchiveJob[]> {
    const jobs = await getWebSocketClient().query<ArchiveJob[] | null>('archive_jobs')
    if (!jobs) throw new Error('获取解压任务失败')
    return jobs
}

export async function cancelArchiveJob(id: string): Promise<void> {
    await apiClient.post(`/archive/jobs/${id}/cancel`)
}

// ===== 安装 pkg 到本机（PS5 版） =====

export function isPkgName(name: string): boolean {
    return name.toLowerCase().endsWith('.pkg')
}

export interface PkgInstallJob {
    id: string
    name: string
    /** untracked：系统没回报 content ID，进度只能在主机上看 */
    status: 'running' | 'done' | 'failed' | 'untracked'
    /** 系统的安装阶段，如 downloading / installing */
    stage: string
    done_bytes: number
    total_bytes: number
    error?: string | null
}

export async function listPkgJobs(): Promise<PkgInstallJob[]> {
    return (await getWebSocketClient().query<PkgInstallJob[] | null>('pkg_jobs')) || []
}

/**
 * 成功表示系统已接受，安装在主机后台进行。
 * name：主机下载队列卡片上的名称；icon：卡片封面（PNG / JPG 的 data URL）。都不填就不改
 */
export async function installPkg(path: string, name?: string, icon?: string): Promise<string> {
    const response = await apiClient.post<ApiResponse<string>>('/pkg/install', { path, name, icon }, { timeout: 90000 })
    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '安装失败')
    }
    return response.data.data
}

// ===== 上传 / 下载到浏览器 =====

/** 流式上传一个文件到 dir（同名已存在会被拒绝） */
export async function uploadLocalFile(
    dir: string,
    file: File,
    onProgress: (loaded: number) => void,
    signal?: AbortSignal,
): Promise<void> {
    const response = await apiClient.put<ApiResponse<string>>('/local-files/upload', file, {
        params: { dir, name: file.name },
        headers: { 'Content-Type': 'application/octet-stream' },
        timeout: 0,
        signal, // 中途取消：连接断开，后端删掉写了一半的 .uploading
        onUploadProgress: (e) => onProgress(e.loaded),
    })
    if (response.data.code !== 0) {
        throw new Error(response.data.message || '上传失败')
    }
}

/**
 * 文件地址（下载 / 预览）。浏览器直接打开链接、<img> 都带不了 Authorization 头，
 * 所以先把令牌写进只对 /api/v1/local-files 生效的 Cookie。
 */
export function localFileUrl(path: string, inline = false): string {
    const token = localStorage.getItem(WEB_AUTH_ACCESS_TOKEN_KEY)
    if (token) {
        document.cookie = `${WEB_AUTH_ACCESS_TOKEN_KEY}=${token}; path=/api/v1/local-files; SameSite=Strict`
    }
    return `/api/v1/local-files/download?path=${encodeURIComponent(path)}${inline ? '&inline=true' : ''}${scopeAll ? '&all=true' : ''}`
}

/** 让浏览器直接下载（大文件不经过内存） */
export function downloadLocalFile(path: string): void {
    const a = document.createElement('a')
    a.href = localFileUrl(path)
    a.download = ''
    document.body.appendChild(a)
    a.click()
    a.remove()
}

export async function renameLocalFile(path: string, newName: string): Promise<void> {
    const response = await apiClient.post<ApiResponse<string>>('/local-files/rename', { path, new_name: newName })
    if (response.data.code !== 0) {
        throw new Error(response.data.message || '重命名失败')
    }
}

// ===== 文件管理：新建文件夹、属性与权限、复制 / 移动、校验 =====

async function call<T>(promise: Promise<{ data: ApiResponse<T> }>, fallback: string): Promise<T> {
    const { data } = await promise
    if (data.code !== 0) throw Object.assign(new Error(data.message || fallback), { code: data.code })
    return data.data as T
}

export function mkdirLocal(dir: string, name: string): Promise<string> {
    return call(apiClient.post('/local-files/mkdir', { dir, name }), '新建文件夹失败')
}

export interface StatInfo {
    path: string
    name: string
    kind: 'file' | 'directory' | 'symlink' | 'other'
    link_target: string | null
    size: number
    /** 权限位，如 0o755 */
    mode: number
    uid: number
    gid: number
    modified: number
    accessed: number
    changed: number
    files: number
    dirs: number
    /** 文件夹统计超时，数字不全 */
    partial: boolean
}

export function statLocal(path: string): Promise<StatInfo> {
    return call(apiClient.get('/local-files/stat', { params: { path }, timeout: 60000 }), '读取属性失败')
}

export function chmodLocal(path: string, mode: string, recursive: boolean): Promise<string> {
    return call(apiClient.post('/local-files/chmod', { path, mode, recursive }, { timeout: 0 }), '修改权限失败')
}

export interface FileJob {
    id: string
    kind: 'copy' | 'move' | 'zip' | 'md5' | 'crc32' | 'verify'
    title: string
    status: 'running' | 'done' | 'failed' | 'cancelled'
    result: string | null
    error: string | null
    done_bytes: number
    total_bytes: number
}

export function startHash(path: string, algo: 'md5' | 'crc32' | 'verify'): Promise<string> {
    return call(apiClient.post('/local-files/hash', { path, algo }), '校验失败')
}

/** 粘贴的目标里已有同名（message 是重名的名字），带上 onConflict 再粘贴一次 */
export const PASTE_CONFLICT = 4090

export function startPaste(sources: string[], destDir: string, mode: 'copy' | 'move', onConflict?: 'overwrite' | 'keep'): Promise<string> {
    return call(apiClient.post('/local-files/paste', { sources, dest_dir: destDir, mode, on_conflict: onConflict }), '粘贴失败')
}

export type ZipLevel = 'store' | 'fast' | 'normal' | 'best'

/** 把文件 / 文件夹压缩成 dest（zip 的完整路径），后台任务 */
export function startZip(source: string, dest: string, level: ZipLevel): Promise<string> {
    return call(apiClient.post('/local-files/zip', { source, dest, level }), '压缩失败')
}

export async function listFileJobs(): Promise<FileJob[]> {
    return (await getWebSocketClient().query<FileJob[] | null>('file_jobs')) || []
}

export async function cancelFileJob(id: string): Promise<void> {
    await apiClient.post(`/local-files/jobs/${id}/cancel`)
}
