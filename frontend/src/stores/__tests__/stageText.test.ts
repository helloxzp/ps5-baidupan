import { describe, it, expect } from 'vitest'
import { stageText } from '../localTasks'

describe('stageText', () => {
  it('translates known stages in any case, unknown English as 安装中', () => {
    expect(stageText('downloading')).toBe('下载中')
    expect(stageText('Installing')).toBe('安装中')
    expect(stageText('Decompressing')).toBe('安装中')
    expect(stageText('')).toBe('')
  })
})
