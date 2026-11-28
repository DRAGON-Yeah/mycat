# MongoDB MVP 手工烟测

> 适用版本：含 MongoDB 支持的 Mycat 版本（MongoDB Phase 1 MVP）
> 前置：Docker 可用；已完成 `npm install` 与 Rust 工具链安装。

MongoDB 与 SQL 引擎、Redis 完全独立：没有 SQL 控制台、查询页签和表设计器，使用文档浏览器与 JSON 命令控制台。

## 0. 启动本地 MongoDB

```bash
docker compose up -d mongodb
docker exec mycat-mongo mongosh --quiet \
  --username navicat --password navicat --authenticationDatabase admin \
  --eval 'db.adminCommand({ ping: 1 })'
# 期望输出：{ ok: 1 }
```

连接参数：

| 项 | 值 |
| --- | --- |
| 主机 | `127.0.0.1` |
| 端口 | `27018` |
| 用户名 | `navicat` |
| 密码 | `navicat` |
| 默认数据库 | 可留空；只影响默认库，认证库固定为 `admin` |

## 1. 连接

1. `npm run tauri dev` 启动应用。
2. 点击「连接」→「新建连接」。
3. 引擎选择 **MongoDB**；显示名 `local-mongo`；主机/端口/账号按上表填写，默认数据库可留空。
4. 点击「测试连接」→ 期望提示「连接成功」。若失败，优先检查密码与认证库：认证库固定为 `admin`。
5. 保存后，左侧连接树出现绿色 MongoDB 图标。
6. 反向用例：
   - 端口填 `0` → 保存被拦截。
   - 密码改错 → 测试连接显示可读的 MongoDB 认证错误，应用不崩溃。
   - 主机填 `mongodb://127.0.0.1` → 提示只填写地址。

## 2. 准备测试数据

```bash
docker exec mycat-mongo mongosh --quiet \
  --username navicat --password navicat --authenticationDatabase admin \
  mycat_test --eval '
    db.users.deleteMany({});
    db.users.insertMany([
      { name: "alice", age: 24, tags: ["vip"], profile: { city: "SH" } },
      { name: "bob", age: 31, tags: ["new"] },
      { name: "carol", age: 18 }
    ]);
  '
```

## 3. 库与集合浏览

1. 展开 `local-mongo` 连接 → 期望显示数据库列表（含 `admin`、`mycat_test` 等）。
2. 点击 `mycat_test` → 期望打开「MongoDB」页签，左侧集合列表包含 `users`，并自动选中第一个集合。
3. 右侧文档列表显示 3 篇文档；`_id` 列位于第一列。

## 4. 查询与分页

1. 筛选框输入 `{ "age": { "$gt": 20 } }` → 点击「查询」/回车，期望显示 alice、bob，共 2 篇。
2. 排序框输入 `{ "age": -1 }` → 查询，期望 bob 在 alice 之前。
3. 每页选择 `20`，翻页按钮在只有一页时禁用。
4. 非法筛选（如 `{oops`）→ 显示 JSON 解析错误，不发起请求。

## 5. 文档编辑 / 插入 / 删除

1. 点击任意文档行 → 右侧出现 JSON 编辑器。
2. 修改 `age` 后「保存」→ 列表刷新且新值生效。
3. 尝试修改 `_id` 后保存 → 提示「文档的 _id 不可修改」。
4. 点击「插入」→ 输入 `{ "name": "dave", "age": 40 }` → 保存后列表出现 4 篇文档。
5. 删除 dave → 确认后列表恢复 3 篇。
6. 非法 JSON（如 `{ "a": }`）→ 编辑器内提示错误，不提交。

## 6. 命令控制台（JSON 命令语法）

控制台不接受 SQL，只接受 MongoDB 命令文档：

```json
{ "find": "users", "filter": { "age": { "$gt": 20 } }, "limit": 20 }
{ "count": "users" }
{ "insert": "users", "documents": [{ "name": "erin" }] }
{ "update": "users", "updates": [{ "q": { "name": "erin" }, "u": { "$set": { "vip": true } } }] }
{ "delete": "users", "deletes": [{ "q": { "name": "erin" }, "limit": 1 }] }
show dbs
show collections
```

1. 逐条执行 → 结果以 JSON 展示，并显示耗时。
2. 执行 `show dbs` → 返回 `{ "ok": 1, "databases": [...] }`。
3. 执行错误命令（如 `{ "find": }`）→ 控制台显示错误，应用不崩溃。
4. `⌘/Ctrl + Enter` 执行；「清空」清除历史。

## 7. 引擎隔离

- [ ] MongoDB 连接下，顶栏不显示「表 / 视图 / 函数 / 查询 / 备份 / Console」。
- [ ] 页签栏没有 `Console` 与「+ 新建查询」，只显示 `MongoDB` 页签。
- [ ] 右键 Mongo 连接没有「新建数据库 / 新建查询 / 运行 SQL 文件」。
- [ ] 快捷键或代码触发 SQL 执行时提示「请使用 MongoDB 工作台」，后端返回明确错误而非崩溃。
- [ ] MySQL / PostgreSQL / SQLite / Redis 的原有界面与行为不变。

## 自动化回归

```bash
cd src-tauri

# MongoDB 全量（含 live，需 docker compose up -d mongodb）
MYCAT_MONGO_TEST=1 MYCAT_MONGO_PORT=27018 \
  MYCAT_MONGO_USER=navicat MYCAT_MONGO_PASSWORD=navicat \
  cargo test --lib mongo_

# 全量单元 / 集成测试
cargo test --lib

# 前端类型检查 + 构建
cd .. && npm run build
```

> 暂不含 GridFS、聚合管道可视化、副本集 / 分片管理、SQL 语法兼容层。
