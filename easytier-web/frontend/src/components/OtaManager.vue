<script setup lang="ts">
import { computed, ref, onUnmounted, watch } from 'vue';
import { Button, Dialog, InputText } from 'primevue';
import { Utils } from 'easytier-frontend-lib';
import type ApiClient from '../modules/api';
import { inspectCore } from '../modules/ota';

interface Package { arch: string; version: string; sha256: string; size: number }
interface Release extends Package { published: boolean; notes: string }
interface NodeInfo {
    seen: number;
    report: { arch: string; sha256: string; previous?: Package };
}
interface Task {
    id: string; machine: string; hostname: string; stage: string; original: string;
    package: Package; detail: string; bytes: number; history: [number, string][];
}
interface Summary { releases: Release[]; devices: Record<string, NodeInfo>; tasks: Task[]; now: number }

const props = defineProps<{ api: ApiClient; devices: Utils.DeviceInfo[] }>();

// 设备与升级记录统一显示控制台名称，原始主机名仅作次要信息
const deviceDisplayName = (device: Utils.DeviceInfo) => Utils.nodeDisplayName({
    hostname: device.hostname,
    alias: device.alias,
    device_id: device.machine_id,
});
const deviceSecondaryName = (device: Utils.DeviceInfo) => {
    const display = deviceDisplayName(device);
    const hostname = device.hostname?.trim();
    return hostname && hostname !== display ? hostname : '';
};
const taskDisplayName = (task: Task) => {
    const device = props.devices.find(d => d.machine_id === task.machine);
    return device ? deviceDisplayName(device) : (task.hostname || task.machine);
};
const open = ref(false);
const data = ref<Summary>();
const selected = ref<string[]>([]);
const version = ref('');
const target = ref('');
const file = ref<File>();
const info = ref<Awaited<ReturnType<typeof inspectCore>>>();
const uploadMessage = ref('');
const uploading = ref(false);
const busy = ref(false);
const error = ref('');
const tab = ref('设备升级');
const labels: Record<string, string> = {
    pending: '等待批次', sent: '已下发', downloading: '下载中', verifying: '校验文件',
    checking: '运行自检', activating: '已确认切换', switching: '切换中', health_checking: '等待健康确认',
    success: '升级成功', failed: '升级失败', rolled_back: '已自动回滚', rollback_failed: '回滚失败',
    cancelled: '已取消', cancelling: '等待取消',
};
const versions = computed(() => [...new Set(data.value?.releases.filter(p => p.published).map(p => p.version))]);
const rows = computed(() => props.devices.map(d => {
    const node = data.value?.devices[d.machine_id];
    const online = !!node && d.online !== false && (data.value!.now - node.seen < 75);
    const task = data.value?.tasks.find(t => t.machine === d.machine_id);
    const active = task && !['success', 'failed', 'cancelled', 'rolled_back', 'rollback_failed'].includes(task.stage);
    const compatible = data.value?.releases.some(p => p.published && p.version === target.value &&
        p.arch === node?.report.arch && p.sha256 !== node?.report.sha256);
    const reason = !node ? '未上报 OTA 能力' : !online ? '离线' : active ? labels[task.stage] :
        !target.value ? '请选择版本' : !compatible ? '无匹配包或已安装' : '可升级';
    return { ...d, node, reason, available: online && !active && compatible, previous: online && !active && node?.report.previous };
}));
const ready = computed(() => rows.value.filter(r => r.available && selected.value.includes(r.machine_id)).map(r => r.machine_id));
let timer: ReturnType<typeof setInterval> | undefined;
let loading = false;
async function refresh() {
    if (loading || busy.value) return;
    loading = true;
    try {
        data.value = await props.api.ota<Summary>();
        if (!versions.value.includes(target.value)) target.value = versions.value.at(-1) ?? '';
    } catch (e: any) {
        error.value = e.response?.data?.message ?? '加载失败';
        clearInterval(timer);
    } finally { loading = false; }
}
watch(open, value => {
    clearInterval(timer);
    if (value) {
        error.value = '';
        void refresh();
        timer = setInterval(() => {
            if (!document.hidden && data.value?.tasks.some(t => !['success','failed','cancelled','rolled_back','rollback_failed'].includes(t.stage)))
                void refresh();
        }, 15000);
    }
});
onUnmounted(() => clearInterval(timer));
async function change(body: object) {
    busy.value = true;
    error.value = '';
    try {
        await props.api.ota(body);
        if ('action' in body && body.action === 'start') {
            selected.value = [];
            tab.value = '升级记录';
        }
    } catch (e: any) { error.value = e.response?.data?.message ?? '操作失败'; }
    finally { busy.value = false; }
    await refresh();
}
function publish(p: Release) {
    const notes = window.prompt('更新说明', p.notes);
    if (notes !== null) void change({ action: 'publish', sha256: p.sha256, notes });
}
function start(machines: string[], rollback = false) {
    if (window.confirm(`确认${rollback ? '回滚到本机上一版' : '升级到 ' + target.value}？共 ${machines.length} 台设备，切换时网络会短暂中断。`))
        void change({ action: 'start', machines, version: target.value, rollback });
}
function remove(p: Release) {
    if (window.confirm('确认删除 ' + p.version + ' / ' + p.arch + '？')) void change({ action: 'delete', sha256: p.sha256 });
}
function resetFile() {
    file.value = undefined;
    info.value = undefined;
    version.value = '';
    uploadMessage.value = '';
}
watch([open, tab], resetFile);
async function pick(event: Event) {
    const input = event.target as HTMLInputElement;
    const selected = input.files?.[0];
    resetFile();
    error.value = '';
    if (!selected) return;
    file.value = selected;
    try {
        const result = await inspectCore(selected);
        if (file.value !== selected) return;
        info.value = result;
        version.value = result.version;
    } catch (e) {
        if (file.value !== selected) return;
        resetFile();
        input.value = '';
        error.value = e instanceof Error ? e.message : '文件读取失败，请重新选择';
    }
}
async function upload(event: Event) {
    if (!file.value || !info.value || busy.value) return;
    const form = event.currentTarget as HTMLFormElement;
    const actual = info.value.version || version.value.trim();
    if (!actual) { error.value = '旧版程序请填写完整版本号'; return; }
    busy.value = uploading.value = true;
    error.value = '';
    try {
        const pkg = await props.api.ota<Package>(file.value, actual);
        resetFile();
        form.reset();
        uploadMessage.value = '上传成功，' + pkg.version + ' / ' + pkg.arch + '，请核对后发布。';
    } catch (e: any) {
        error.value = e.response?.data?.message ?? (e.response?.status === 413 ? '上传文件超过服务端大小限制' : '上传失败，请检查网络和服务端日志');
    } finally { busy.value = uploading.value = false; }
    await refresh();
}
</script>

<template>
    <Button label="远程升级" icon="pi pi-cloud-upload" severity="secondary" outlined @click="open = true" />
    <Dialog v-model:visible="open" modal header="远程升级" :style="{ width: '62rem', maxWidth: '96vw' }">
        <div class="ota">
            <nav>
                <Button label="刷新" icon="pi pi-refresh" text size="small" @click="refresh" />
                <Button v-for="name in ['设备升级', '版本管理', '升级记录']" :key="name" :label="name"
                    :text="tab !== name" size="small" @click="tab = name" />
            </nav>
            <p v-if="error" class="error" role="alert">{{ error }}</p>
            <template v-if="data">
                <section v-if="tab === '设备升级'">
                    <div class="tools">
                        <label>目标版本 <select v-model="target"><option v-for="v in versions" :key="v">{{ v }}</option></select></label>
                        <Button label="全选兼容设备" size="small" text @click="selected = rows.filter(r => r.available).map(r => r.machine_id)" />
                        <Button :label="'升级选中设备 (' + ready.length + ')'" :disabled="busy || !ready.length" size="small" @click="start(ready)" />
                    </div>
                    <p>每种架构先升级一台，成功后最多同时升级 5 台。失败后暂停后续设备，可在升级记录中取消等待任务。</p>
                    <table>
                        <thead><tr><th>设备</th><th>架构</th><th>当前版本</th><th>状态</th><th>操作</th></tr></thead>
                        <tbody><tr v-for="r in rows" :key="r.machine_id">
                            <td><label><input v-model="selected" type="checkbox" :disabled="!r.available" :value="r.machine_id" /> {{ deviceDisplayName(r) }}<span v-if="deviceSecondaryName(r)" class="ota-secondary mono-value">{{ deviceSecondaryName(r) }}</span></label></td>
                            <td>{{ r.node?.report.arch || '—' }}</td><td>{{ r.easytier_version }}</td><td>{{ r.reason }}</td>
                            <td><Button label="升级" size="small" text :disabled="busy || !r.available" @click="start([r.machine_id])" />
                                <Button v-if="r.previous" :label="'回滚到 ' + r.previous.version" size="small" text severity="secondary" :disabled="busy" @click="start([r.machine_id], true)" /></td>
                        </tr></tbody>
                    </table>
                </section>
                <section v-else-if="tab === '版本管理'">
                    <form class="tools" @submit.prevent="upload">
                        <input type="file" required :disabled="busy" aria-label="Linux easytier-core 文件" @change="pick" />
                        <label v-if="info">版本号
                            <InputText v-model="version" required :readonly="!!info.version" :disabled="busy"
                                :placeholder="info.version ? '' : '请填写完整版本号'" aria-label="版本号" />
                        </label>
                        <Button size="small" type="submit" :label="uploading ? '上传中…' : '上传'" :loading="uploading" :disabled="!info || busy" />
                    </form>
                    <p role="status">
                        <template v-if="info && file">
                            Linux · {{ info.target || info.arch }} · {{ (file.size / 1048576).toFixed(2) }} MiB
                            <span v-if="info.version"> · 已自动识别版本 {{ info.version }}</span>
                            <strong v-else> · 旧包没有内置版本，请手动填写完整版本号后上传。</strong>
                        </template>
                        <template v-else-if="file">正在识别文件…</template>
                        <template v-else>{{ uploadMessage || '请选择解压后的 Linux easytier-core，最大 128 MiB。新版自动识别版本，旧版需要手填。' }}</template>
                    </p>
                    <table>
                        <thead><tr><th>版本</th><th>架构</th><th>文件</th><th>状态</th><th>操作</th></tr></thead>
                        <tbody><tr v-for="p in data.releases" :key="p.sha256">
                            <td>{{ p.version }}</td><td>{{ p.arch }}</td>
                            <td><details><summary>{{ (p.size / 1048576).toFixed(1) }} MiB</summary><code>{{ p.sha256 }}</code><p>{{ p.notes }}</p></details></td>
                            <td>{{ p.published ? '已发布' : '未发布' }}</td>
                            <td><Button v-if="p.published" label="停用" text size="small" :disabled="busy" @click="change({ action: 'disable', sha256: p.sha256 })" />
                                <template v-else><Button label="发布" text size="small" :disabled="busy" @click="publish(p)" />
                                    <Button label="删除" text size="small" severity="danger" :disabled="busy" @click="remove(p)" /></template></td>
                        </tr></tbody>
                    </table>
                </section>
                <section v-else>
                    <p v-if="!data.tasks.length">暂无升级记录</p>
                    <details v-for="t in data.tasks" :key="t.id" class="task">
                        <summary>{{ taskDisplayName(t) }} · {{ t.original }} → {{ t.package.version }} · {{ labels[t.stage] }}
                            <span v-if="t.stage === 'downloading'">{{ Math.floor(t.bytes / t.package.size * 100) }}%</span></summary>
                        <p v-for="([at, stage], i) in t.history" :key="i">{{ new Date(at * 1000).toLocaleString() }}　{{ labels[stage] }}</p>
                        <p v-if="t.detail" class="error">{{ t.detail }}</p>
                        <Button v-if="['pending','sent','downloading','checking','verifying'].includes(t.stage)" text size="small"
                            label="取消任务" :disabled="busy" @click="change({ action: 'cancel', id: t.id })" />
                    </details>
                </section>
            </template>
        </div>
    </Dialog>
</template>

<style scoped>
.ota { min-height: 20rem; }
nav, .tools { display: flex; align-items: center; flex-wrap: wrap; gap: .6rem; margin-bottom: 1rem; }
section { overflow-x: auto; }
select { padding: .45rem; border: 1px solid var(--p-content-border-color); border-radius: .4rem; background: var(--p-content-background); color: inherit; }
table { width: 100%; border-collapse: collapse; white-space: nowrap; }
th, td, .task { text-align: left; padding: .75rem; border-bottom: 1px solid var(--p-content-border-color); }
p { margin: .65rem 0; font-size: .9rem; color: var(--p-text-muted-color); }
summary { cursor: pointer; }
code, details p { white-space: normal; overflow-wrap: anywhere; }
.ota-secondary { display: block; font-size: .75rem; color: var(--p-text-muted-color); }
.error { color: var(--p-red-500); }
</style>
