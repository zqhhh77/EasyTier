import { IPv4, IPv6 } from 'ip-num/IPNumber'
import { Ipv4Addr, Ipv4Inet, Ipv6Addr } from '../types/network'

export function ipv4ToString(ip: Ipv4Addr | null | undefined) {
    if (!ip) {
        return ''
    }
    return IPv4.fromNumber(ip.addr ?? 0).toString()
}

export function ipv4InetToString(ip: Ipv4Inet | undefined) {
    if (ip?.address === undefined) {
        return 'undefined'
    }
    return `${ipv4ToString(ip.address)}/${ip.network_length ?? 0}`
}

export function ipv6ToString(ip: Ipv6Addr | null | undefined) {
    if (!ip) {
        return ''
    }
    return IPv6.fromBigInt(
        (BigInt(ip.part1 ?? 0) << BigInt(96))
        + (BigInt(ip.part2 ?? 0) << BigInt(64))
        + (BigInt(ip.part3 ?? 0) << BigInt(32))
        + BigInt(ip.part4 ?? 0),
    ).toString()
}

function toHexString(uint64: bigint, padding = 9): string {
    let hexString = uint64.toString(16);
    while (hexString.length < padding) {
        hexString = '0' + hexString;
    }
    return hexString;
}

function uint32ToUuid(part1: number, part2: number, part3: number, part4: number): string {
    // 将两个 uint64 转换为 16 进制字符串
    const part1Hex = toHexString(BigInt(part1), 8);
    const part2Hex = toHexString(BigInt(part2), 8);
    const part3Hex = toHexString(BigInt(part3), 8);
    const part4Hex = toHexString(BigInt(part4), 8);

    // 构造 UUID 格式字符串
    const uuid = `${part1Hex.substring(0, 8)}-${part2Hex.substring(0, 4)}-${part2Hex.substring(4, 8)}-${part3Hex.substring(0, 4)}-${part3Hex.substring(4, 8)}${part4Hex.substring(0, 12)}`;

    return uuid;
}

export interface UUID {
    part1?: number;
    part2?: number;
    part3?: number;
    part4?: number;
}

export function UuidToStr(uuid: UUID | null | undefined): string {
    if (!uuid) {
        return '';
    }
    return uint32ToUuid(uuid.part1 ?? 0, uuid.part2 ?? 0, uuid.part3 ?? 0, uuid.part4 ?? 0);
}

export function StrToUuid(uuid: string): UUID {
    const hex = uuid.replace(/-/g, '');
    if (!/^[0-9a-fA-F]{32}$/.test(hex)) {
        throw new Error(`Invalid UUID: ${uuid}`);
    }

    return {
        part1: Number.parseInt(hex.slice(0, 8), 16),
        part2: Number.parseInt(hex.slice(8, 16), 16),
        part3: Number.parseInt(hex.slice(16, 24), 16),
        part4: Number.parseInt(hex.slice(24, 32), 16),
    };
}

export interface Location {
    country: string | undefined;
    city: string | undefined;
    region: string | undefined;
}

export interface DeviceNetwork {
    network_id: string;
    display_name: string;
    network_name: string;
}

export interface DeviceInfo {
    hostname: string;
    alias?: string;
    public_ip: string;
    running_network_count: number;
    report_time: string;
    easytier_version: string;
    running_network_instances?: Array<string>;
    machine_id: string;
    location: Location | undefined;
    networks?: Array<DeviceNetwork>;
    online?: boolean;
    last_seen?: string;
}

export function buildDeviceInfo(device: any): DeviceInfo {
    const runningInstances = device.info?.running_network_instances ?? [];
    let dev_info: DeviceInfo = {
        hostname: device.info?.hostname,
        alias: device.alias || undefined,
        public_ip: device.client_url,
        running_network_instances: runningInstances.map((instance: any) => UuidToStr(instance)),
        running_network_count: runningInstances.length,
        report_time: device.info?.report_time,
        easytier_version: device.info?.easytier_version,
        machine_id: UuidToStr(device.info?.machine_id),
        location: device.location,
        networks: device.networks ?? [],
        online: device.online ?? false,
        last_seen: device.last_seen,
    };

    return dev_info;
}

// write a class to run a function periodically and can be stopped by calling stop(), use setTimeout to trigger the function
export class PeriodicTask {
    private interval: number;
    private task: (() => Promise<void>) | undefined;
    private timer: any;

    constructor(task: () => Promise<void>, interval: number) {
        this.interval = interval;
        this.task = task;
    }

    _runTaskHelper(nextInterval: number) {
        this.timer = setTimeout(async () => {
            if (this.task) {
                await this.task();
                this._runTaskHelper(this.interval);
            }
        }, nextInterval);
    }

    start() {
        this._runTaskHelper(0);
    }

    stop() {
        this.task = undefined;
        clearTimeout(this.timer);
    }
}

// 控制台内统一显示名：主机名覆盖优先，其次设备别名，最后设备上报主机名或设备 ID。
// 设备侧上报的 hostname 始终保持原样，以下规则只用于控制台展示。
export interface NodeDisplayNameSource {
    hostname?: string | null;
    hostname_override?: string | null;
    alias?: string | null;
    device_id?: string | null;
    runtime_virtual_ipv4?: string | null;
    virtual_ipv4?: string | null;
    allocated_ipv4?: string | null;
}

export type NodeDisplayNameResolver = (hostname?: string | null, ipv4?: string | null) => string;

export function nodeDisplayName(source: NodeDisplayNameSource): string {
    const candidates = [source.hostname_override, source.alias, source.hostname, source.device_id];
    for (const candidate of candidates) {
        const value = candidate?.trim();
        if (value)
            return value;
    }
    return '';
}

function ipv4AddressText(ipv4?: string | null): string {
    return ipv4?.split('/')[0]?.trim() ?? '';
}

export function buildNodeDisplayNameResolver(sources: readonly NodeDisplayNameSource[]): NodeDisplayNameResolver {
    const byIpv4 = new Map<string, string>();
    const byHostname = new Map<string, string>();
    for (const source of sources) {
        const name = nodeDisplayName(source);
        if (!name)
            continue;

        for (const rawIpv4 of [source.runtime_virtual_ipv4, source.virtual_ipv4, source.allocated_ipv4]) {
            const ipv4 = ipv4AddressText(rawIpv4);
            if (ipv4 && !byIpv4.has(ipv4))
                byIpv4.set(ipv4, name);
        }
        for (const rawHostname of [source.hostname, source.hostname_override]) {
            const hostname = rawHostname?.trim();
            if (hostname && !byHostname.has(hostname))
                byHostname.set(hostname, name);
        }
    }

    return (hostname, ipv4) => {
        const ip = ipv4AddressText(ipv4);
        const host = hostname?.trim();
        return (ip && byIpv4.get(ip)) || (host && byHostname.get(host)) || host || '';
    };
}
