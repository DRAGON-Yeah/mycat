import { useEffect, useMemo, useRef, useState } from "react";
import { isMongoEngine } from "../connections/types";
import { useWorkspaceStore } from "../../stores/workspaceStore";
import {
  mongoDeleteDocument,
  mongoFindDocuments,
  mongoInsertDocument,
  mongoListCollections,
  mongoListDatabases,
  mongoReplaceDocument,
  mongoRunCommand,
  type MongoDocPage,
} from "./mongoApi";

type MongoDoc = Record<string, unknown>;

type CommandEntry = {
  id: number;
  command: string;
  ok: boolean;
  output: string;
  elapsedMs: number | null;
};

const PAGE_SIZES = [20, 50, 100, 200];
const MAX_COMMAND_OUTPUT = 200_000;

const COMMAND_EXAMPLES = [
  '{ "find": "users", "filter": {}, "limit": 20 }',
  '{ "count": "users" }',
  '{ "insert": "users", "documents": [{ "name": "neo" }] }',
  '{ "update": "users", "updates": [{ "q": { "name": "neo" }, "u": { "$set": { "vip": true } } }] }',
  '{ "delete": "users", "deletes": [{ "q": { "name": "neo" }, "limit": 1 }] }',
  "show dbs",
  "show collections",
];

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function idText(value: unknown): string {
  if (value && typeof value === "object" && "$oid" in value) {
    return String((value as { $oid?: unknown }).$oid ?? "");
  }
  return cellText(value);
}

function cellText(value: unknown): string {
  if (value === null) return "null";
  if (value === undefined) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

function previewCell(value: unknown, limit = 120): string {
  const text = cellText(value);
  return text.length > limit ? `${text.slice(0, limit)}…` : text;
}

function parseObject(text: string, label: string): MongoDoc {
  const trimmed = text.trim();
  if (!trimmed) throw new Error(`${label}不能为空`);
  const value: unknown = JSON.parse(trimmed);
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    throw new Error(`${label}必须是 JSON 对象`);
  }
  return value as MongoDoc;
}

export function MongoWorkspace() {
  const activeConnection = useWorkspaceStore((s) => s.activeConnection);
  const selectedDatabase = useWorkspaceStore((s) => s.selectedDatabase);
  const selectedCollection = useWorkspaceStore((s) => s.selectedTable);
  const openMongo = useWorkspaceStore((s) => s.openMongo);

  const connectionId = activeConnection?.id ?? "";
  const database =
    selectedDatabase || activeConnection?.database?.trim() || "";
  const isMongo = isMongoEngine(activeConnection?.engine);

  const [databases, setDatabases] = useState<string[]>([]);
  const [collections, setCollections] = useState<string[]>([]);
  const [collectionsError, setCollectionsError] = useState<string | null>(null);

  const [filterDraft, setFilterDraft] = useState("{}");
  const [sortDraft, setSortDraft] = useState("");
  const [appliedFilter, setAppliedFilter] = useState("{}");
  const [appliedSort, setAppliedSort] = useState("");
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(50);
  const [pageData, setPageData] = useState<MongoDocPage | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadTick, setReloadTick] = useState(0);

  const [selectedDoc, setSelectedDoc] = useState<MongoDoc | null>(null);
  const [editingNew, setEditingNew] = useState(false);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [editorError, setEditorError] = useState<string | null>(null);

  const [command, setCommand] = useState(COMMAND_EXAMPLES[0]);
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<CommandEntry[]>([]);
  const historySeq = useRef(0);

  const collection =
    selectedCollection && collections.includes(selectedCollection)
      ? selectedCollection
      : null;

  useEffect(() => {
    if (!isMongo || !connectionId) return;
    let cancelled = false;
    void mongoListDatabases(connectionId)
      .then((list) => {
        if (!cancelled) setDatabases(list);
      })
      .catch((err) => {
        if (!cancelled) setError(errorText(err));
      });
    return () => {
      cancelled = true;
    };
  }, [connectionId, isMongo]);

  useEffect(() => {
    if (!isMongo || !connectionId || !database) {
      setCollections([]);
      return;
    }
    let cancelled = false;
    setCollectionsError(null);
    setPage(1);
    void mongoListCollections(connectionId, database)
      .then((list) => {
        if (cancelled) return;
        setCollections(list);
        if (list.length > 0 && (!selectedCollection || !list.includes(selectedCollection))) {
          openMongo({
            connection: activeConnection ?? undefined,
            database,
            collection: list[0],
          });
        }
      })
      .catch((err) => {
        if (!cancelled) setCollectionsError(errorText(err));
      });
    return () => {
      cancelled = true;
    };
    // selectedCollection/openMongo belong to the picker flow; only reload on db change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [connectionId, database, isMongo, reloadTick]);

  useEffect(() => {
    if (!connectionId || !database || !collection) {
      setPageData(null);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    setSelectedDoc(null);
    setEditingNew(false);
    void mongoFindDocuments({
      connectionId,
      database,
      collection,
      filter: appliedFilter,
      sort: appliedSort,
      page,
      pageSize,
    })
      .then((result) => {
        if (!cancelled) setPageData(result);
      })
      .catch((err) => {
        if (!cancelled) setError(errorText(err));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    connectionId,
    database,
    collection,
    appliedFilter,
    appliedSort,
    page,
    pageSize,
    reloadTick,
  ]);

  const documents = pageData?.documents ?? [];
  const total = pageData?.total ?? 0;
  const totalPages = Math.max(1, Math.ceil(total / pageSize));

  const columns = useMemo(() => {
    const keys = new Set<string>();
    for (const doc of documents) {
      for (const key of Object.keys(doc)) keys.add(key);
    }
    const rest = [...keys].filter((key) => key !== "_id").sort();
    return ["_id", ...rest].slice(0, 9);
  }, [documents]);

  function reload() {
    setReloadTick((tick) => tick + 1);
  }

  function applyQuery() {
    try {
      if (filterDraft.trim()) parseObject(filterDraft, "筛选条件");
      if (sortDraft.trim()) parseObject(sortDraft, "排序");
    } catch (err) {
      setError(errorText(err));
      return;
    }
    setError(null);
    setSelectedDoc(null);
    setEditingNew(false);
    setPage(1);
    setAppliedFilter(filterDraft.trim() || "{}");
    setAppliedSort(sortDraft.trim());
  }

  function selectCollection(name: string) {
    if (!activeConnection) return;
    setSelectedDoc(null);
    setEditingNew(false);
    setEditorError(null);
    setPage(1);
    openMongo({
      connection: activeConnection,
      database,
      collection: name,
    });
  }

  function startInsert() {
    if (!collection) return;
    setEditorError(null);
    setSelectedDoc(null);
    setEditingNew(true);
    setDraft('{\n  \n}');
  }

  function startEdit(doc: MongoDoc) {
    setEditorError(null);
    setEditingNew(false);
    setSelectedDoc(doc);
    setDraft(JSON.stringify(doc, null, 2));
  }

  function closeEditor() {
    if (saving) return;
    setSelectedDoc(null);
    setEditingNew(false);
    setEditorError(null);
  }

  async function saveDocument() {
    if (!connectionId || !database || !collection) return;
    let document: MongoDoc;
    try {
      document = parseObject(draft, "文档");
    } catch (err) {
      setEditorError(errorText(err));
      return;
    }
    setSaving(true);
    setEditorError(null);
    try {
      if (editingNew) {
        await mongoInsertDocument({
          connectionId,
          database,
          collection,
          document: JSON.stringify(document),
        });
      } else {
        if (!selectedDoc || !("_id" in selectedDoc)) {
          throw new Error("该文档缺少 _id，无法保存");
        }
        await mongoReplaceDocument({
          connectionId,
          database,
          collection,
          id: JSON.stringify(selectedDoc._id),
          document: JSON.stringify(document),
        });
      }
      setSelectedDoc(null);
      setEditingNew(false);
      reload();
    } catch (err) {
      setEditorError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function deleteDocument(doc: MongoDoc) {
    if (!connectionId || !database || !collection) return;
    if (!("_id" in doc)) {
      setError("该文档缺少 _id，无法删除");
      return;
    }
    if (!window.confirm("确定删除这篇文档？此操作不可撤销。")) return;
    try {
      await mongoDeleteDocument({
        connectionId,
        database,
        collection,
        id: JSON.stringify(doc._id),
      });
      if (selectedDoc === doc) closeEditor();
      reload();
    } catch (err) {
      setError(errorText(err));
    }
  }

  async function runCommand() {
    if (!connectionId || !database) return;
    const text = command.trim();
    if (!text) return;
    setRunning(true);
    try {
      const result = await mongoRunCommand({
        connectionId,
        database,
        command: text,
      });
      const output = JSON.stringify(result.value, null, 2) ?? "";
      historySeq.current += 1;
      setHistory((prev) =>
        [
          {
            id: historySeq.current,
            command: text,
            ok: true,
            output:
              output.length > MAX_COMMAND_OUTPUT
                ? `${output.slice(0, MAX_COMMAND_OUTPUT)}\n…（输出已截断）`
                : output,
            elapsedMs: result.elapsedMs,
          },
          ...prev,
        ].slice(0, 30),
      );
    } catch (err) {
      historySeq.current += 1;
      setHistory((prev) =>
        [
          {
            id: historySeq.current,
            command: text,
            ok: false,
            output: errorText(err),
            elapsedMs: null,
          },
          ...prev,
        ].slice(0, 30),
      );
    } finally {
      setRunning(false);
    }
  }

  if (!activeConnection || !isMongo) {
    return (
      <div className="workspace-content">
        <h1>MongoDB</h1>
        <p>请先在左侧打开一个 MongoDB 连接，再选择数据库。</p>
      </div>
    );
  }

  const dbOptions = databases.length > 0 ? databases : database ? [database] : [];
  const showEditor = editingNew || selectedDoc !== null;

  return (
    <div className="mongo-workspace">
      <div className="mongo-toolbar">
        <label className="mongo-db-select">
          数据库
          <select
            value={database}
            onChange={(e) =>
              openMongo({
                connection: activeConnection,
                database: e.target.value,
                collection: null,
              })
            }
          >
            {!database && <option value="">选择数据库</option>}
            {dbOptions.map((item) => (
              <option key={item} value={item}>
                {item}
              </option>
            ))}
          </select>
        </label>
        <span className="mongo-count">
          {collections.length} 个集合 · {total} 篇文档
        </span>
        <button type="button" onClick={reload} disabled={loading}>
          刷新
        </button>
      </div>

      {(error || collectionsError) && (
        <div className="mongo-error">{error || collectionsError}</div>
      )}

      <div className="mongo-body">
        <div className="mongo-collections">
          <div className="mongo-collections-head">集合</div>
          <div className="mongo-collection-rows">
            {collections.length === 0 && (
              <div className="mongo-empty">
                {database ? "该数据库没有集合" : "请选择数据库"}
              </div>
            )}
            {collections.map((name) => (
              <button
                key={name}
                type="button"
                className={`mongo-collection-row ${name === collection ? "is-active" : ""}`}
                onClick={() => selectCollection(name)}
              >
                {name}
              </button>
            ))}
          </div>
        </div>

        <div className="mongo-main">
          <div className="mongo-filterbar">
            <label className="mongo-filter-field">
              筛选
              <input
                value={filterDraft}
                onChange={(e) => setFilterDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") applyQuery();
                }}
                placeholder='{ "age": { "$gt": 18 } }'
                spellCheck={false}
              />
            </label>
            <label className="mongo-filter-field mongo-sort-field">
              排序
              <input
                value={sortDraft}
                onChange={(e) => setSortDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") applyQuery();
                }}
                placeholder='{ "_id": -1 }'
                spellCheck={false}
              />
            </label>
            <button type="button" onClick={applyQuery} disabled={loading}>
              查询
            </button>
            <button
              type="button"
              onClick={startInsert}
              disabled={!collection}
              title="插入文档"
            >
              插入
            </button>
            <label className="mongo-page-size">
              每页
              <select
                value={pageSize}
                onChange={(e) => {
                  setPageSize(Number(e.target.value));
                  setPage(1);
                }}
              >
                {PAGE_SIZES.map((size) => (
                  <option key={size} value={size}>
                    {size}
                  </option>
                ))}
              </select>
            </label>
          </div>

          <div className={`mongo-content ${showEditor ? "has-editor" : ""}`}>
            <div className="mongo-docs">
              {!collection ? (
                <div className="mongo-empty">选择左侧集合浏览文档</div>
              ) : loading ? (
                <div className="mongo-empty">加载中…</div>
              ) : documents.length === 0 ? (
                <div className="mongo-empty">没有匹配的文档</div>
              ) : (
                <div className="mongo-doc-table" role="table">
                  <div
                    className="mongo-doc-row mongo-doc-head"
                    role="row"
                    style={{
                      gridTemplateColumns: `repeat(${columns.length}, minmax(120px, 1fr)) 76px`,
                    }}
                  >
                    {columns.map((key) => (
                      <span key={key} role="columnheader">
                        {key}
                      </span>
                    ))}
                    <span role="columnheader">操作</span>
                  </div>
                  <div className="mongo-doc-rows">
                    {documents.map((doc, index) => (
                      <div
                        key={index}
                        className={`mongo-doc-row ${selectedDoc === doc ? "is-active" : ""}`}
                        role="row"
                        style={{
                          gridTemplateColumns: `repeat(${columns.length}, minmax(120px, 1fr)) 76px`,
                        }}
                        onClick={() => startEdit(doc)}
                      >
                        {columns.map((key) => (
                          <span
                            key={key}
                            role="cell"
                            className={
                              key === "_id" ? "mongo-cell-id" : "mongo-cell"
                            }
                            title={cellText(doc[key])}
                          >
                            {key === "_id"
                              ? idText(doc[key])
                              : previewCell(doc[key])}
                          </span>
                        ))}
                        <span className="mongo-row-actions" role="cell">
                          <button
                            type="button"
                            className="mongo-danger"
                            onClick={(e) => {
                              e.stopPropagation();
                              void deleteDocument(doc);
                            }}
                            title="删除文档"
                          >
                            删除
                          </button>
                        </span>
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {collection && (
                <div className="mongo-pager">
                  <button
                    type="button"
                    disabled={page <= 1 || loading}
                    onClick={() => setPage((value) => Math.max(1, value - 1))}
                  >
                    上一页
                  </button>
                  <span>
                    第 {page} / {totalPages} 页 · 共 {total} 篇
                  </span>
                  <button
                    type="button"
                    disabled={page >= totalPages || loading}
                    onClick={() => setPage((value) => value + 1)}
                  >
                    下一页
                  </button>
                </div>
              )}
            </div>

            {showEditor && (
              <div className="mongo-editor">
                <div className="mongo-editor-head">
                  <span>
                    {editingNew ? "插入文档" : "编辑文档"}
                    {collection ? ` · ${collection}` : ""}
                  </span>
                  <button type="button" onClick={closeEditor} disabled={saving}>
                    关闭
                  </button>
                </div>
                <textarea
                  value={draft}
                  onChange={(e) => setDraft(e.target.value)}
                  spellCheck={false}
                  className="mongo-editor-text"
                />
                {editorError && (
                  <div className="mongo-editor-error">{editorError}</div>
                )}
                <div className="mongo-editor-actions">
                  <button
                    type="button"
                    onClick={() => void saveDocument()}
                    disabled={saving}
                  >
                    {saving ? "保存中…" : "保存"}
                  </button>
                  {!editingNew && selectedDoc && (
                    <button
                      type="button"
                      className="mongo-danger"
                      onClick={() => void deleteDocument(selectedDoc)}
                      disabled={saving}
                    >
                      删除
                    </button>
                  )}
                </div>
              </div>
            )}
          </div>
        </div>
      </div>

      <div className="mongo-console">
        <div className="mongo-console-head">
          <span className="mongo-console-title">MongoDB 命令</span>
          <span className="mongo-console-hint">
            JSON 命令语法，例如 {COMMAND_EXAMPLES[0]}
          </span>
          <button
            type="button"
            onClick={() => setHistory([])}
            disabled={history.length === 0}
          >
            清空
          </button>
        </div>
        <div className="mongo-console-output">
          {history.length === 0 ? (
            <div className="mongo-console-empty">
              支持 find / count / insert / update / delete 等数据库命令，以及
              show dbs、show collections。
            </div>
          ) : (
            history.map((entry) => (
              <div key={entry.id} className="mongo-console-entry">
                <div className="mongo-console-cmd">
                  <span className="mongo-prompt">mongo&gt;</span>
                  <code>{entry.command}</code>
                  {entry.elapsedMs !== null && (
                    <span className="mongo-console-time">
                      {entry.elapsedMs} ms
                    </span>
                  )}
                </div>
                <pre
                  className={`mongo-console-reply ${entry.ok ? "" : "is-error"}`}
                >
                  {entry.output}
                </pre>
              </div>
            ))
          )}
        </div>
        <div className="mongo-console-input">
          <input
            value={command}
            onChange={(e) => setCommand(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                e.preventDefault();
                void runCommand();
              }
            }}
            placeholder='{ "find": "users", "filter": {} }'
            spellCheck={false}
          />
          <button
            type="button"
            onClick={() => void runCommand()}
            disabled={running || !database}
          >
            {running ? "执行中…" : "运行 (⌘/Ctrl+Enter)"}
          </button>
        </div>
      </div>
    </div>
  );
}
