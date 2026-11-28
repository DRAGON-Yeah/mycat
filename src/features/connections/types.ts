export type EngineType =
  | "mysql"
  | "postgres"
  | "sqlite"
  | "redis"
  | "mongodb";

/** MongoDB 使用文档/JSON 命令语法，与 SQL 引擎完全分开。 */
export function isMongoEngine(engine: string | null | undefined): boolean {
  const value = String(engine ?? "").toLowerCase();
  return value === "mongodb" || value === "mongo";
}

export function isRedisEngine(engine: string | null | undefined): boolean {
  return String(engine ?? "").toLowerCase() === "redis";
}

/** Redis / MongoDB：无 SQL 表结构，使用各自的工作台。 */
export function isNoSqlEngine(engine: string | null | undefined): boolean {
  return isRedisEngine(engine) || isMongoEngine(engine);
}

export type ConnectionDto = {
  id: string;
  name: string;
  engine: EngineType | string;
  host?: string | null;
  port?: number | null;
  database?: string | null;
  user?: string | null;
  sslMode: string;
  sslTrust: boolean;
  sshEnabled: boolean;
  sshHost?: string | null;
  sshPort?: number | null;
  sshUser?: string | null;
  color?: string | null;
  starred: boolean;
  groupName?: string | null;
  hidden: boolean;
  secretRef?: string | null;
  createdAt: string;
  updatedAt: string;
  hasPassword: boolean;
};

export type UpsertConnectionInput = {
  id?: string;
  name: string;
  engine: EngineType;
  host?: string;
  port?: number;
  database?: string;
  user?: string;
  password?: string;
  sslMode?: string;
  sslTrust?: boolean;
  sshEnabled?: boolean;
  sshHost?: string;
  sshPort?: number;
  sshUser?: string;
  sshPassword?: string;
  color?: string;
  starred?: boolean;
  groupName?: string;
  hidden?: boolean;
};
