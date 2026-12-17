import { describe, expect, it } from 'vitest'
import { buildNodeDisplayNameResolver, nodeDisplayName } from '../src/modules/utils'

describe('console node display names', () => {
  it('prefers hostname override, then alias, then reported hostname, then device id', () => {
    expect(nodeDisplayName({
      hostname_override: '覆盖名',
      alias: '别名',
      hostname: 'raw-host',
      device_id: 'device-1',
    })).toBe('覆盖名')
    expect(nodeDisplayName({ alias: '别名', hostname: 'raw-host', device_id: 'device-1' })).toBe('别名')
    expect(nodeDisplayName({ hostname: 'raw-host', device_id: 'device-1' })).toBe('raw-host')
    expect(nodeDisplayName({ device_id: 'device-1' })).toBe('device-1')
  })

  it('resolves peers by virtual IPv4 before raw hostname and preserves fallback', () => {
    const resolve = buildNodeDisplayNameResolver([
      {
        hostname: 'raw-a',
        alias: '控制台 A',
        device_id: 'a',
        runtime_virtual_ipv4: '10.126.126.1/24',
      },
      {
        hostname: 'raw-b',
        hostname_override: '控制台 B',
        device_id: 'b',
        virtual_ipv4: '10.126.126.2/24',
      },
    ])

    expect(resolve('raw-a', '10.126.126.1/24')).toBe('控制台 A')
    expect(resolve('other-name', '10.126.126.2')).toBe('控制台 B')
    expect(resolve('raw-a')).toBe('控制台 A')
    expect(resolve('raw-b')).toBe('控制台 B')
    expect(resolve('unknown-host', '10.126.126.99')).toBe('unknown-host')
    expect(resolve(undefined, '10.126.126.99')).toBe('')
  })
})
