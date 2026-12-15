// 仅读取 ELF 头、节表、节名和 OTA 元数据，避免在浏览器里加载整个升级包。
export async function inspectCore(file: File) {
    if (file.size > 128 * 1024 * 1024) throw new Error('升级文件不能超过 128 MiB');
    const invalid = '升级包的 ELF 节表或版本信息无效';
    async function read(offset: number, size: number) {
        if (offset > file.size || size > file.size - offset) throw new Error(invalid);
        return new DataView(await file.slice(offset, offset + size).arrayBuffer());
    }
    if (file.size < 64) throw new Error('文件过小，请选择完整的 easytier-core');
    const header = await read(0, 64);
    if (header.getUint32(0) !== 0x7f454c46 || header.getUint8(5) !== 1 ||
        ![0, 3].includes(header.getUint8(7)) || ![2, 3].includes(header.getUint16(16, true)))
        throw new Error('请选择解压后的 Linux easytier-core 可执行文件');
    const bits = header.getUint8(4);
    const machine = header.getUint16(18, true);
    const arch = bits === 1 && machine === 40 ? 'arm' :
        bits === 2 && machine === 183 ? 'aarch64' : bits === 2 && machine === 62 ? 'x86_64' : '';
    if (!arch) throw new Error('不支持该 CPU 架构或程序位数');
    const is64 = bits === 2;
    const word = (v: DataView, pos: number) => is64 ? Number(v.getBigUint64(pos, true)) : v.getUint32(pos, true);
    const start = word(header, is64 ? 40 : 32);
    const fields = is64 ? 58 : 46;
    const stride = header.getUint16(fields, true);
    const count = header.getUint16(fields + 2, true);
    const names = header.getUint16(fields + 4, true);
    const legacy = { arch, version: '', target: '' };
    if (!start && !count) return legacy;
    if (!start || stride !== (is64 ? 64 : 40) || names >= count) throw new Error(invalid);
    if (!names) return legacy;
    const table = await read(start, stride * count);
    function section(index: number, limit: number) {
        const offset = word(table, index + (is64 ? 24 : 16));
        const size = word(table, index + (is64 ? 32 : 20));
        if (size > limit) throw new Error(invalid);
        return read(offset, size);
    }
    const strings = new Uint8Array((await section(names * stride, 4 * 1024 * 1024)).buffer);
    const name = new TextEncoder().encode('.easytier.ota\0');
    for (let i = 0; i < table.byteLength; i += stride) {
        const pos = table.getUint32(i, true);
        if (!name.every((value, j) => strings[pos + j] === value)) continue;
        const info = new TextDecoder().decode(await section(i, 256));
        const [version, target] = info.split('\n');
        if (!/^[a-zA-Z0-9._+~-]{1,100}$/.test(version) || !target?.startsWith(arch) || !target.includes('-linux-'))
            throw new Error(invalid);
        return { arch, version, target };
    }
    return legacy;
}
