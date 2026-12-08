import { describe, expect, it } from 'vitest'
import { finishedRecords, toIndicator } from '../taskSummary'
import type { TransferSummary } from '@/api/taskSummary'

function summary(partial: Partial<TransferSummary>): TransferSummary {
  return {
    total: 0,
    completed: 0,
    failed: 0,
    remaining: 0,
    active: 0,
    total_bytes: 0,
    done_bytes: 0,
    speed: 0,
    scanning: false,
    items: [],
    ...partial,
  }
}

describe('toIndicator', () => {
  it('没有进行中的批次时不显示', () => {
    expect(toIndicator(undefined)).toBeNull()
    expect(toIndicator(summary({ total: 3, completed: 2, failed: 1 }))).toBeNull()
  })

  it('按字节计算百分比并向下取整', () => {
    const ind = toIndicator(summary({ total: 30, completed: 12, remaining: 18, active: 2, total_bytes: 1000, done_bytes: 999 }))
    expect(ind).toMatchObject({ completed: 12, total: 30, remaining: 18, percent: 99, paused: false })
  })

  it('只有正在扫描时进度才不确定', () => {
    expect(toIndicator(summary({ remaining: 1, active: 1, total_bytes: 100, done_bytes: 10, scanning: true }))!.percent).toBeNull()
    // 总字节未知但没在扫描：显示 0%，不播放动画
    expect(toIndicator(summary({ remaining: 1, active: 1 }))!.percent).toBe(0)
  })

  it('未完成任务全部暂停时标记为暂停，进度为已知值', () => {
    const ind = toIndicator(summary({ remaining: 5, active: 0, total_bytes: 200, done_bytes: 100, scanning: true }))
    expect(ind).toMatchObject({ paused: true, percent: 50 })
  })
})

describe('finishedRecords', () => {
  const item = (id: string) => ({ id, kind: 'file' as const, name: id, paused: false, total_bytes: 1, done_bytes: 0, speed: 0 })

  it('消失的任务按完成 / 失败数的增量记录，删掉的不记', () => {
    const prev = summary({ completed: 1, failed: 0, items: [item('a'), item('b'), item('c')] })
    const next = summary({ completed: 2, failed: 1, items: [] })
    expect(finishedRecords(prev, next, '下载').map(r => [r.name, r.status])).toEqual([['a', 'done'], ['b', 'failed']])
    expect(finishedRecords(undefined, next, '下载')).toEqual([])
  })
})
