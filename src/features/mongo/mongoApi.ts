import { invoke } from "../../lib/invoke";

export type MongoDocPage = {
  /** relaxed Extended JSON 文档 */
  documents: Record<string, unknown>[];
  total: number;
  page: number;
  pageSize: number;
};

export type MongoCommandResult = {
  value: unknown;
  elapsedMs: number;
};

export function mongoListDatabases(connectionId: string) {
  return invoke<string[]>("mongo_list_databases", { connectionId });
}

export function mongoListCollections(connectionId: string, database: string) {
  return invoke<string[]>("mongo_list_collections", { connectionId, database });
}

export function mongoFindDocuments(args: {
  connectionId: string;
  database: string;
  collection: string;
  filter?: string;
  sort?: string;
  page?: number;
  pageSize?: number;
}) {
  return invoke<MongoDocPage>("mongo_find_documents", {
    connectionId: args.connectionId,
    database: args.database,
    collection: args.collection,
    filter: args.filter ?? "{}",
    sort: args.sort?.trim() ? args.sort : null,
    page: args.page ?? 1,
    pageSize: args.pageSize ?? 50,
  });
}

export function mongoInsertDocument(args: {
  connectionId: string;
  database: string;
  collection: string;
  document: string;
}) {
  return invoke<unknown>("mongo_insert_document", args);
}

export function mongoReplaceDocument(args: {
  connectionId: string;
  database: string;
  collection: string;
  id: string;
  document: string;
}) {
  return invoke<number>("mongo_replace_document", args);
}

export function mongoDeleteDocument(args: {
  connectionId: string;
  database: string;
  collection: string;
  id: string;
}) {
  return invoke<number>("mongo_delete_document", args);
}

export function mongoRunCommand(args: {
  connectionId: string;
  database: string;
  command: string;
}) {
  return invoke<MongoCommandResult>("mongo_run_command", args);
}
