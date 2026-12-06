<script setup lang="ts">
import InvocationsList, { type InvocationStat } from '@/components/dashboard/InvocationsList.vue'
import SidebarPanel from '@/components/dashboard/SidebarPanel.vue'
import OverviewStats from '@/components/dashboard/OverviewStats.vue'
import type { OverviewStat } from '@/components/dashboard/OverviewStats.vue'
import type { InvocationGraphPoint } from '@/components/dashboard/InvocationsGraph.vue'
import { computed, onMounted, onUnmounted, reactive, ref } from 'vue'
import { $api } from '@/composables/useAPI'

const abortController = new AbortController()

const loadingStats = ref(true)
const stats = reactive<{
  invocations: InvocationStat[]
  invocationTimeline: InvocationGraphPoint[]
  metrics: {
    avgLatencyMs: number
    // changes vs the previous 24 hours; null when the previous 24 hours have no data
    errorRateChangePct: number | null
    errorRatePct: number
    invocationsChangePct: number | null
    latencyChangeMs: number | null
    totalInvocations: number
  }
  functions: {
    total: number
    active: number
    degraded: number
    disabled: number
  }
}>({
  invocations: [],
  invocationTimeline: [],
  metrics: {
    avgLatencyMs: 0,
    errorRateChangePct: 0,
    errorRatePct: 0,
    invocationsChangePct: 0,
    latencyChangeMs: 0,
    totalInvocations: 0,
  },
  functions: {
    total: 0,
    active: 0,
    degraded: 0,
    disabled: 0,
  },
})

// e.g. "2 disabled, 1 degraded"; "all active" when there is nothing to report
const functionsSummary = (functions: typeof stats.functions): string => {
  if (functions.total === 0) {
    return 'no functions yet'
  }
  const parts: string[] = []
  if (functions.disabled > 0) {
    parts.push(`${functions.disabled} disabled`)
  }
  if (functions.degraded > 0) {
    parts.push(`${functions.degraded} degraded`)
  }
  return parts.length > 0 ? parts.join(', ') : 'all active'
}

// Summary line, arrow and colour of a change vs yesterday. `higherIsBetter` says which direction is green.
const changeSummary = (
  change: number | null,
  unit: string,
  higherIsBetter: boolean,
): Pick<OverviewStat, 'summary' | 'summaryIcon' | 'summaryColor'> => {
  if (change === null) {
    return { summary: 'no data for yesterday', summaryColor: 'text-muted' }
  }
  if (change === 0) {
    return { summary: 'no changes vs yesterday', summaryColor: 'text-muted' }
  }
  const better = change > 0 === higherIsBetter
  return {
    summary: `${change > 0 ? '+' : ''}${change}${unit} vs yesterday`,
    summaryIcon: change > 0 ? 'i-lucide-arrow-up' : 'i-lucide-arrow-down',
    summaryColor: better ? 'text-success' : 'text-error',
  }
}

const overviewStats = computed<OverviewStat[]>(() => {
  return [
    {
      header: 'Total invocations (24h)',
      value: stats.metrics.totalInvocations,
      ...changeSummary(stats.metrics.invocationsChangePct, '%', true),
    },
    {
      header: 'Avg latency',
      value: stats.metrics.avgLatencyMs,
      valueUnit: 'ms',
      ...changeSummary(stats.metrics.latencyChangeMs, ' ms', false),
    },
    {
      header: 'Error rate',
      value: stats.metrics.errorRatePct,
      valueUnit: '%',
      // difference of two percentages (percentage points), shown with "%" as dashboards usually do
      ...changeSummary(stats.metrics.errorRateChangePct, '%', false),
    },
    {
      header: 'Active functions',
      value: `${stats.functions.active}/${stats.functions.total}`,
      summary: functionsSummary(stats.functions),
      summaryColor: stats.functions.degraded > 0 ? 'text-warning' : 'text-muted',
    },
  ]
})

const fetchStats = async () => {
  loadingStats.value = true

  try {
    const statsResp = await $api('/stats', {
      credentials: 'include',
      signal: abortController.signal,
    })

    stats.invocations = statsResp.invocations
    stats.invocationTimeline = statsResp.usageOverTime
    stats.metrics = statsResp.metrics
    stats.functions = statsResp.functions
  } catch (e) {
    console.error(e)
  }

  loadingStats.value = false
}

onMounted(() => {
  fetchStats()
})
onUnmounted(() => {
  abortController.abort()
})
</script>

<template>
  <UDashboardGroup>
    <SidebarPanel />
    <div class="flex flex-col w-full h-full">
      <UDashboardNavbar title="Overview" icon="i-lucide-house" class="w-full" />
      <UDashboardPanel class="flex-1 min-h-0 overflow-y-auto px-6 py-4 gap-y-4">
        <OverviewStats :overview-stats="overviewStats" :loading="loadingStats" />
        <div class="flex gap-4 flex-col md:flex-row">
          <UCard class="w-full md:w-3/5 h-full">
            <div class="text-highlighted font-bold">Invocations over time</div>
            <InvocationsGraph :loading="loadingStats" :usage-data="stats.invocationTimeline" />
          </UCard>
          <InvocationsList
            :loading="loadingStats"
            class="w-full md:w-2/5"
            :invocations="stats.invocations"
          />
        </div>
      </UDashboardPanel>
    </div>
  </UDashboardGroup>
</template>
