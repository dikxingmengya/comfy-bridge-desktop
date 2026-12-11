export interface WorkflowNode {
  id: string;
  classType: string;
}

export interface ImportedWorkflow {
  json: string;
  nodes: WorkflowNode[];
  positiveCandidates: WorkflowNode[];
  detectedPositiveNodeId: string;
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function looksLikeTextEncoder(classType: string): boolean {
  return /CLIPTextEncode|TextEncode/i.test(classType);
}

/** 从 ComfyUI "Save (API Format)" 导出的节点表里提取正向文本节点候选。 */
export function parseApiWorkflow(text: string): ImportedWorkflow {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error("文件不是合法 JSON。");
  }

  // 兼容把节点表包在 prompt 字段里的导出。
  if (
    isPlainObject(parsed) &&
    isPlainObject(parsed.prompt) &&
    !parsed.class_type
  ) {
    parsed = parsed.prompt;
  }
  if (!isPlainObject(parsed)) {
    throw new Error("API JSON 顶层必须是节点对象。");
  }

  const entries = Object.entries(parsed).filter(
    (entry): entry is [string, Record<string, unknown>] =>
      isPlainObject(entry[1]) && typeof entry[1].class_type === "string",
  );
  if (entries.length === 0) {
    throw new Error("没有找到 ComfyUI 节点（缺少 class_type）。");
  }

  const nodes: WorkflowNode[] = entries.map(([id, node]) => ({
    id,
    classType: String(node.class_type),
  }));
  const positiveCandidates = nodes.filter((node) =>
    looksLikeTextEncoder(node.classType),
  );

  let detected = "";
  // KSampler.positive 是 [节点 ID, 输出索引]，优先据此识别正向节点。
  for (const [, node] of entries) {
    const classType = String(node.class_type);
    if (!/KSampler/i.test(classType)) continue;
    const inputs = isPlainObject(node.inputs) ? node.inputs : {};
    const link = inputs.positive;
    if (
      Array.isArray(link) &&
      typeof link[0] === "string" &&
      positiveCandidates.some((candidate) => candidate.id === link[0])
    ) {
      detected = link[0];
      break;
    }
  }
  if (!detected && positiveCandidates.length > 0) {
    detected = positiveCandidates[0].id;
  }
  if (!detected) {
    throw new Error("没有找到 CLIPTextEncode 正向文本节点。");
  }

  return {
    json: JSON.stringify(parsed, null, 2),
    nodes,
    positiveCandidates,
    detectedPositiveNodeId: detected,
  };
}

export function workflowNodeCount(workflowJson: string): number {
  if (!workflowJson.trim()) return 0;
  try {
    return parseApiWorkflow(workflowJson).nodes.length;
  } catch {
    return 0;
  }
}
