import axios from 'axios'
import type { ApiResponse, FileEntry, ListDirectoryResponse, SortField, SortOrder } from './filesystem'

const WEB_AUTH_ACCESS_TOKEN_KEY = 'web_auth_access_token'

const apiClient = axios.create({
    baseURL: '/api/v1',
    timeout: 30000,
})

apiClient.interceptors.request.use(
    (config) => {
        const token = localStorage.getItem(WEB_AUTH_ACCESS_TOKEN_KEY)
        if (token) {
            config.headers.Authorization = `Bearer ${token}`
        }
        return config
    },
    (error) => Promise.reject(error)
)

export type { FileEntry, ListDirectoryResponse, SortField, SortOrder }

export interface DeleteLocalFilesData {
    deleted_count: number
    failed_paths: string[]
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

export async function startExtract(path: string, password?: string): Promise<string> {
    const response = await apiClient.post<ApiResponse<string>>('/archive/extract', { path, password })
    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '解压失败')
    }
    return response.data.data
}

export async function listArchiveJobs(): Promise<ArchiveJob[]> {
    const response = await apiClient.get<ApiResponse<ArchiveJob[]>>('/archive/jobs')
    if (response.data.code !== 0 || !response.data.data) {
        throw new Error(response.data.message || '获取解压任务失败')
    }
    return response.data.data
}

export async function cancelArchiveJob(id: string): Promise<void> {
    await apiClient.post(`/archive/jobs/${id}/cancel`)
}

// ===== 安装 pkg 到本机（PS5 版） =====

export function isPkgName(name: string): boolean {
    return name.toLowerCase().endsWith('.pkg')
}

/** 成功表示系统已接受，安装在主机后台进行 */
export async function installPkg(path: string): Promise<string> {
    const response = await apiClient.post<ApiResponse<string>>('/pkg/install', { path }, { timeout: 90000 })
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
): Promise<void> {
    const response = await apiClient.put<ApiResponse<string>>('/local-files/upload', file, {
        params: { dir, name: file.name },
        headers: { 'Content-Type': 'application/octet-stream' },
        timeout: 0,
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
    return `/api/v1/local-files/download?path=${encodeURIComponent(path)}${inline ? '&inline=true' : ''}`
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
