import type { DrawerState, EngineSpec, Settings } from "$contracts";

/** All engines: the user's order first, then the rest as in the registry. */
export function orderEngines(
  engines: EngineSpec[],
  settings: Pick<Settings, "engineOrder">,
): EngineSpec[] {
  const byId = new Map(engines.map((e) => [e.id, e]));
  const out: EngineSpec[] = [];
  for (const id of settings.engineOrder) {
    const spec = byId.get(id);
    if (spec) {
      out.push(spec);
      byId.delete(id);
    }
  }
  return [...out, ...byId.values()];
}

/** What every engine menu offers; mirrors `build_action_buttons` in overlay.rs. */
export function enabledEngines(
  engines: EngineSpec[],
  settings: Pick<Settings, "engineOrder" | "disabledEngines">,
): EngineSpec[] {
  return orderEngines(engines, settings).filter((e) => !settings.disabledEngines.includes(e.id));
}

/**
 * Id of the capture that an action in the drawer would use, or null when the
 * active tab was made from a capture that is no longer kept.
 */
export function repeatableCapture(drawer: DrawerState): number | null {
  const active = drawer.tabs.find((t) => t.id === drawer.active);
  if (active && active.captureId !== drawer.lastCaptureId) return null;
  return drawer.lastCaptureId;
}

/** Move a whole row, including disabled engines, to a final list position. */
export function moveEngineTo(order: string[], id: string, index: number): string[] {
  const from = order.indexOf(id);
  if (from < 0 || from === index || index < 0 || index >= order.length) return order;
  const next = [...order];
  next.splice(from, 1);
  next.splice(index, 0, id);
  return next;
}
