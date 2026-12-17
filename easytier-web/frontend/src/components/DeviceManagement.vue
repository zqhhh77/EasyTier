<script setup lang="ts">
import { NetworkTypes, Utils, Api, RemoteManagement } from 'easytier-frontend-lib';
import { computed, ref, watch } from 'vue';
import ApiClient, { type CentralNetworkMember } from '../modules/api';
import { useRoute, useRouter } from 'vue-router';


const props = defineProps<{
    api: ApiClient;
    deviceList: Array<Utils.DeviceInfo> | undefined;
}>();

const emits = defineEmits(['update']);

const route = useRoute();
const router = useRouter();

const deviceId = computed<string>(() => {
    return route.params.deviceId as string;
});

const instanceId = computed<string>(() => {
    return route.params.instanceId as string;
});

const deviceInfo = computed<Utils.DeviceInfo | undefined | null>(() => {
    return deviceId.value ? props.deviceList?.find((device) => device.machine_id === deviceId.value) : null;
});

const selectedInstanceId = computed({
    get() {
        return instanceId.value;
    },
    set(value: string) {
        console.log("selectedInstanceId", value);
        router.push({ name: 'deviceManagement', params: { deviceId: deviceId.value, instanceId: value } });
    }
});

const remoteClient = computed<Api.RemoteClient>(() => props.api.get_remote_client(deviceId.value));

// 设置页的节点信息来自设备上报的 Core 状态，原始主机名不包含控制台别名或成员覆盖名；
// 这里按当前网络读取控制台成员，并把设备列表中的最新别名合并进来，仅用于界面展示。
const members = ref<CentralNetworkMember[]>([]);
watch(instanceId, async (networkId, _, onCleanup) => {
    let active = true;
    onCleanup(() => { active = false; });
    if (!networkId) {
        members.value = [];
        return;
    }
    try {
        const resp = await props.api.list_network_members(networkId);
        if (active) members.value = resp.members ?? [];
    } catch {
        if (active) members.value = [];
    }
}, { immediate: true });

const nodeDisplayNameSources = computed<Utils.NodeDisplayNameSource[]>(() => {
    const devices = props.deviceList ?? [];
    const devicesById = new Map(devices.map(device => [device.machine_id, device]));
    const sources: Utils.NodeDisplayNameSource[] = members.value.map((member) => {
        const device = devicesById.get(member.device_id);
        return {
            hostname: member.hostname,
            hostname_override: member.hostname_override,
            alias: device?.alias || member.alias,
            device_id: member.device_id,
            runtime_virtual_ipv4: member.runtime_virtual_ipv4,
            virtual_ipv4: member.virtual_ipv4,
            allocated_ipv4: member.allocated_ipv4,
        };
    });
    const memberIds = new Set(members.value.map(member => member.device_id));
    for (const device of devices) {
        if (!device.machine_id || memberIds.has(device.machine_id)) continue;
        sources.push({
            hostname: device.hostname,
            alias: device.alias,
            device_id: device.machine_id,
        });
    }
    return sources;
});

const nodeDisplayNameResolver = computed(() =>
    Utils.buildNodeDisplayNameResolver(nodeDisplayNameSources.value));

const newConfigGenerator = () => {
    const config = NetworkTypes.DEFAULT_NETWORK_CONFIG();
    config.hostname = deviceInfo.value?.hostname;
    return config;
};

</script>

<template>
    <RemoteManagement :api="remoteClient" v-model:instance-id="selectedInstanceId"
        :new-config-generator="newConfigGenerator"
        :resolve-node-display-name="nodeDisplayNameResolver" />
</template>

<style scoped>
.device-management {
    height: 100%;
    display: flex;
    flex-direction: column;
}

.network-content {
    flex: 1;
    overflow-y: auto;
}

/* 按钮样式 */
.button-container {
    gap: 0.5rem;
}

.create-button {
    font-weight: 600;
    min-width: 3rem;
}

/* 菜单样式定制 */
:deep(.p-menu) {
    min-width: 12rem;
    box-shadow: 0 0.5rem 1rem rgba(0, 0, 0, 0.15);
    padding: 0.25rem;
}

:deep(.p-menu .p-menuitem) {
    border-radius: 0.25rem;
}

:deep(.p-menu .p-menuitem-link) {
    padding: 0.65rem 1rem;
    font-size: 0.9rem;
}

:deep(.p-menu .p-menuitem-icon) {
    margin-right: 0.75rem;
}

:deep(.p-menu .p-menuitem.p-error .p-menuitem-text,
    .p-menu .p-menuitem.p-error .p-menuitem-icon) {
    color: var(--red-500);
}

:deep(.p-menu .p-menuitem:hover.p-error .p-menuitem-link) {
    background-color: var(--red-50);
}

/* 按钮图标样式 */
:deep(.p-button-icon-only) {
    width: 2.5rem !important;
    padding: 0.5rem !important;
}

:deep(.p-button-icon-only .p-button-icon) {
    font-size: 1rem;
}

/* 网络选择相关样式 */
.network-label {
    white-space: nowrap;
}

:deep(.network-select-container) {
    max-width: 100%;
}

/* Responsive design for mobile devices */
@media (max-width: 768px) {
    .network-header {
        padding: 0.75rem;
    }

    .network-content {
        padding: 0.75rem;
    }

    /* 在小屏幕上缩短网络标签文本 */
    .network-label {
        font-size: 0.9rem;
    }
}
</style>