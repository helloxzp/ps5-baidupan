import { mount } from '@vue/test-utils'
import { defineComponent, h } from 'vue'
import { describe, expect, it, vi } from 'vitest'
import { localFileUrl, withScope } from '@/api/localFiles'
import { useLocalFileOps, type LocalFileOps } from '../useLocalFileOps'

// 挂载时会查一次任务列表：都给空
vi.mock('@/api/localFiles', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/localFiles')>()),
  listArchiveJobs: vi.fn().mockResolvedValue([]),
  listPkgJobs: vi.fn().mockResolvedValue([]),
  listFileJobs: vi.fn().mockResolvedValue([]),
}))

function setup(dir: string, scopeAll: boolean): LocalFileOps {
  let ops!: LocalFileOps
  mount(defineComponent({
    setup() {
      ops = useLocalFileOps({ dir, names: [], scopeAll, onRefresh: () => {} })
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
