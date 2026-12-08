import { mount } from '@vue/test-utils'
import { defineComponent, h, nextTick } from 'vue'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { localFileUrl, withScope } from '@/api/localFiles'
import { useLocalTasksStore } from '@/stores/localTasks'
import { useLocalFileOps, type LocalFileOps } from '../useLocalFileOps'

// 挂载时会查一次任务列表：都给空
vi.mock('@/api/localFiles', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/localFiles')>()),
  listArchiveJobs: vi.fn().mockResolvedValue([]),
  listPkgJobs: vi.fn().mockResolvedValue([]),
  listFileJobs: vi.fn().mockResolvedValue([]),
}))

beforeEach(() => setActivePinia(createPinia()))

function setup(dir: string, scopeAll: boolean, onRefresh = () => {}): LocalFileOps {
  let ops!: LocalFileOps
  mount(defineComponent({
    setup() {
      ops = useLocalFileOps({ dir, names: [], scopeAll, onRefresh })
      return () => h('div')
    },
  }))
  return ops
}

const file = (path: string) => ({
  id: path, name: path.split('/').pop()!, path, entryType: 'file' as const, size: 1, createdAt: '', updatedAt: '',
})
const keys = (ops: LocalFileOps, path: string) => ops.menuItems(file(path)).map(i => i.key)

describe('useLocalFileOps', () => {
  it('任务在全局：两个界面看到同一份解压进度，任务改动了文件时都刷新', async () => {
    const r1 = vi.fn(), r2 = vi.fn()
    const a = setup('/a', false, r1)
    const b = setup('/b', false, r2)
    const tasks = useLocalTasksStore()
    tasks.extracting['/a/x.zip'] = {
      id: '1', archive: '/a/x.zip', status: 'running', dest: null, error: null, error_code: null, done_bytes: 0, total_bytes: 0,
    }
    expect(a.extractLabel(file('/a/x.zip'))).toBe('解压中')
    expect(b.extractLabel(file('/a/x.zip'))).toBe('解压中')
    tasks.changed++
    await nextTick()
    expect(r1).toHaveBeenCalledTimes(1)
    expect(r2).toHaveBeenCalledTimes(1)
  })

  it('系统目录范围：用户区外只读，菜单里没有改动类操作', () => {
    const ops = setup('/system', true)
    expect(ops.readOnly).toBe(true)
    expect(keys(ops, '/system/a.zip')).toEqual(['download', 'extract', 'copy', 'zip', 'props', 'md5', 'crc32'])
  })

  it('系统目录范围：外接盘里可改，按文件类型给出解压 / 安装', () => {
    const ops = setup('/mnt/ext1/download', true)
    expect(ops.readOnly).toBe(false)
    expect(keys(ops, '/mnt/ext1/download/g.pkg')).toEqual(
      ['download', 'install', 'rename', 'cut', 'copy', 'zip', 'props', 'md5', 'crc32', 'delete'],
    )
    // 盘的根本身不能改
    expect(ops.canModify({ path: '/mnt/ext1' })).toBe(false)
  })

  it('下载目录范围：都能改', () => {
    const ops = setup('/whatever', false)
    expect(ops.readOnly).toBe(false)
    expect(keys(ops, '/whatever/n.txt')).toContain('delete')
  })

  it('范围只对 withScope 里的那次调用生效，不会留到后面', () => {
    expect(withScope(true, () => localFileUrl('/a'))).toContain('all=true')
    expect(localFileUrl('/a')).not.toContain('all=true')
  })
})
