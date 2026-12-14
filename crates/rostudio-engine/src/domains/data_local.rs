//! Local/persisted DataStore backend for offline and playtest sessions.
pub const SOURCE: &str = r###"local local_mode, create, set_props, persist = ...
local M = __rs_lua_methods

-- Weak-keyed side tables keep Lua-side state attached to real DataStore /
-- OrderedDataStore / DataStoreKeyInfo Instances without leaking memory.
local store_registry = {}
local handle_state = setmetatable({}, { __mode = "k" })
local handle_records = setmetatable({}, { __mode = "k" })
local info_payloads = setmetatable({}, { __mode = "k" })

local did_warn_local = false
local version_seq = 0

local function clone_value(val, depth)
    if type(val) ~= "table" or (depth or 0) > 32 then
        return val
    end
    local dup = {}
    for k, v in pairs(val) do
        dup[k] = clone_value(v, (depth or 0) + 1)
    end
    return dup
end

local function timestamp_ms()
    if DateTime then
        return DateTime.now().UnixTimestampMillis
    end
    return math.floor(os.time() * 1000)
end

local function next_version_id(ms)
    version_seq += 1
    return string.format("%016X.%010d.%016X.01", ms, version_seq, ms)
end

local function instantiate(class_name, props)
    if create then
        local inst = create(class_name)
        if set_props and props then
            set_props(inst, props)
        end
        return inst
    end
    return props
end

local function require_state(handle)
    local st = handle_state[handle]
    if not st then
        error("DataStore handle is unavailable", 0)
    end
    return st
end

local function sync_persist(st, key, value)
    if persist and persist.set and st.storage_id then
        persist.set(st.storage_id, key, value)
    end
end

local function validate_page_size(raw, allow_zero)
    local n = raw == nil and 50 or tonumber(raw)
    local min_allowed = allow_zero and 0 or 1
    if n == nil or n % 1 ~= 0 or n < min_allowed or n > 100 then
        error("Invalid page size", 0)
    end
    return n == 0 and 50 or n
end

local function build_cursor_pages(class_name, items, page_size, key_of, item_builder)
    local pages, cursors = {}, {}
    local total = #items
    for start_idx = 1, total, page_size do
        local end_idx = math.min(start_idx + page_size - 1, total)
        local page = {}
        for idx = start_idx, end_idx do
            table.insert(page, item_builder(items[idx]))
        end
        table.insert(pages, page)
        table.insert(cursors, end_idx < total and key_of(items[end_idx]) or "")
    end
    local cursor_props = { Cursor = cursors[1] or "" }
    local pager = __rs_pages_list(class_name, pages, function(page_idx)
        cursor_props.Cursor = cursors[page_idx] or ""
    end)
    if set_props then
        set_props(pager, cursor_props)
    end
    return pager
end

local function extract_metadata(options)
    if options == nil then
        return {}
    end
    local ok, meta = pcall(function()
        return options:GetMetadata()
    end)
    return (ok and type(meta) == "table") and meta or {}
end

local function get_record(handle, key)
    local map = handle_records[handle]
    return map and map[tostring(key)] or nil
end

local function make_key_info(rec)
    if not rec then
        return nil
    end
    local info = instantiate("DataStoreKeyInfo", {
        Version = rec.version,
        CreatedTime = rec.created,
        UpdatedTime = rec.updated,
    })
    if create then
        info_payloads[info] = { metadata = rec.metadata, ids = rec.ids }
    end
    return info
end

local function commit_record(handle, key, value, ids, metadata)
    local st = require_state(handle)
    local k = tostring(key)
    local map = handle_records[handle]
    if not map then
        map = {}
        handle_records[handle] = map
    end
    local ms = timestamp_ms()
    local ver = next_version_id(ms)
    local rec = map[k]
    if rec then
        rec.version = ver
        rec.updated = ms
    else
        rec = { version = ver, created = ms, updated = ms }
        map[k] = rec
    end
    rec.ids = clone_value(ids or {})
    rec.metadata = clone_value(metadata or {})
    st.data[k] = clone_value(value)
    st.updated = ms
    sync_persist(st, k, st.data[k])
    return rec
end

local function emit_update(handle, key, value)
    local st = require_state(handle)
    local ev = st.listeners and st.listeners[tostring(key)]
    if ev then
        ev:Fire(clone_value(value))
    end
end

function M.GetMetadata(self)
    local payload = info_payloads[self]
    if payload then
        return clone_value(payload.metadata)
    end
    error("DataStoreKeyInfo has no metadata", 0)
end

function M.GetUserIds(self)
    local payload = info_payloads[self]
    if payload then
        return clone_value(payload.ids)
    end
    error("DataStoreKeyInfo has no user ids", 0)
end

local StoreOps = {}
StoreOps.__index = StoreOps

function StoreOps:GetAsync(key)
    local st = require_state(self)
    local val = clone_value(st.data[tostring(key)])
    if st.ordered or val == nil then
        return val
    end
    return val, make_key_info(get_record(self, key))
end

function StoreOps:SetAsync(key, value, ids, options)
    local st = require_state(self)
    if st.ordered then
        local k = tostring(key)
        st.data[k] = clone_value(value)
        st.updated = timestamp_ms()
        sync_persist(st, k, st.data[k])
        emit_update(self, key, value)
        return
    end
    local rec = commit_record(self, key, value, ids, extract_metadata(options))
    emit_update(self, key, value)
    return rec.version
end

function StoreOps:OnUpdate(key, callback)
    local st = require_state(self)
    st.listeners = st.listeners or {}
    local k = tostring(key)
    if not st.listeners[k] then
        st.listeners[k] = Instance.new("BindableEvent")
    end
    local conn = st.listeners[k].Event:Connect(function(v)
        callback(clone_value(v))
    end)
    if st.data[k] ~= nil then
        local snapshot = clone_value(st.data[k])
        task.defer(function()
            if conn.Connected then
                callback(snapshot)
            end
        end)
    end
    return conn
end

function StoreOps:BatchGetAsync(keys)
    local st = require_state(self)
    if not st.ordered then
        error('{"errorType":"BatchGetUnsupportedOperation","errorMessage":"BatchGetAsync is not supported.","callbackMessage":"BatchGetAsync is not supported."}', 0)
    end
    if #keys == 0 then
        error("OrderedDataStore BatchGetAsync keys array cannot be empty.", 0)
    end
    if #keys > 100 then
        error("OrderedDataStore BatchGetAsync exceeded the 100 key limit.", 0)
    end
    local result = {}
    for _, key in ipairs(keys) do
        if type(key) ~= "string" then
            error("513: Attribute keys format is invalid", 0)
        end
        if st.data[key] ~= nil then
            result[key] = { value = clone_value(st.data[key]) }
        end
    end
    return result
end

function StoreOps:UpdateAsync(key, transform)
    local st = require_state(self)
    local k = tostring(key)
    local prev = clone_value(st.data[k])
    if st.ordered then
        local next_val = transform(prev)
        if next_val ~= nil then
            st.data[k] = clone_value(next_val)
            st.updated = timestamp_ms()
            sync_persist(st, k, st.data[k])
            emit_update(self, key, next_val)
        end
        return next_val
    end
    local rec = get_record(self, key)
    local next_val, next_ids, next_meta = transform(prev, prev ~= nil and make_key_info(rec) or nil)
    if next_val == nil then
        return nil
    end
    next_ids = next_ids or (rec and rec.ids)
    next_meta = next_meta or (rec and rec.metadata)
    rec = commit_record(self, key, next_val, next_ids, next_meta)
    emit_update(self, key, next_val)
    return clone_value(next_val), make_key_info(rec)
end

function StoreOps:IncrementAsync(key, delta, user_ids, options)
    local st = require_state(self)
    local k = tostring(key)
    local next_val = (tonumber(st.data[k]) or 0) + (tonumber(delta) or 1)
    if st.ordered then
        st.data[k] = next_val
        st.updated = timestamp_ms()
        sync_persist(st, k, next_val)
        emit_update(self, key, next_val)
        return next_val
    end
    local rec = commit_record(self, key, next_val, user_ids, extract_metadata(options))
    emit_update(self, key, next_val)
    return next_val, make_key_info(rec)
end

function StoreOps:RemoveAsync(key)
    local st = require_state(self)
    local k = tostring(key)
    local prior = st.data[k]
    local rec = not st.ordered and get_record(self, key) or nil
    st.data[k] = nil
    st.updated = timestamp_ms()
    sync_persist(st, k, nil)
    emit_update(self, key, nil)
    if rec and handle_records[self] then
        handle_records[self][k] = nil
    end
    if st.ordered or prior == nil then
        return prior
    end
    return prior, make_key_info(rec)
end

function StoreOps:GetSortedAsync(ascending, page_size, min_value, max_value)
    local st = require_state(self)
    local size = validate_page_size(page_size, false)
    local lo = tonumber(min_value)
    local hi = tonumber(max_value)
    local rows = {}
    for k, v in pairs(st.data) do
        local num = tonumber(v)
        local in_lo = lo == nil or (num ~= nil and num >= lo)
        local in_hi = hi == nil or (num ~= nil and num <= hi)
        if in_lo and in_hi then
            table.insert(rows, { key = k, value = v })
        end
    end
    table.sort(rows, function(a, b)
        local lhs, rhs = tonumber(a.value) or 0, tonumber(b.value) or 0
        if ascending then
            return lhs < rhs
        end
        return lhs > rhs
    end)
    local pages = {}
    for i = 1, #rows, size do
        local chunk = {}
        for j = i, math.min(i + size - 1, #rows) do
            table.insert(chunk, rows[j])
        end
        table.insert(pages, chunk)
    end
    return __rs_pages_list("DataStorePages", pages)
end

function StoreOps:ListKeysAsync(prefix, page_size, cursor, _exclude_deleted)
    local st = require_state(self)
    local pfx = prefix ~= nil and tostring(prefix) or ""
    local size = validate_page_size(page_size, true)
    local after = (type(cursor) == "string" and cursor ~= "") and cursor or nil
    local matched = {}
    for k in pairs(st.data) do
        if (pfx == "" or string.sub(k, 1, #pfx) == pfx) and (after == nil or k > after) then
            table.insert(matched, k)
        end
    end
    table.sort(matched)
    return build_cursor_pages("DataStoreKeyPages", matched, size, function(k) return k end, function(k)
        return instantiate("DataStoreKey", { KeyName = k })
    end)
end

for method_name, fn in pairs(StoreOps) do
    if method_name ~= "__index" and type(fn) == "function" then
        local fallback = M[method_name]
        M[method_name] = function(self, ...)
            if handle_state[self] then
                return fn(self, ...)
            end
            if fallback then
                return fallback(self, ...)
            end
            error("Unsupported " .. method_name .. " receiver", 0)
        end
    end
end

local function open_store(name, scope, is_ordered)
    if not did_warn_local then
        did_warn_local = true
        if persist then
            warn("DataStores in rostudio are persisted locally for this place")
        else
            warn("DataStores in rostudio keep data in memory for this play session only")
        end
    end
    local display_name = tostring(name)
    local qualified_name = is_ordered and ("ordered:" .. display_name) or display_name
    local scope_name = tostring(scope or "global")
    local storage_id = qualified_name .. "/" .. scope_name
    local handle = store_registry[storage_id]
    if not handle then
        handle = create and create(is_ordered and "OrderedDataStore" or "DataStore") or setmetatable({}, StoreOps)
        local ms = timestamp_ms()
        local loaded = (persist and persist.load_store and persist.load_store(storage_id)) or {}
        handle_state[handle] = {
            name = qualified_name,
            storage_id = storage_id,
            raw_name = display_name,
            scope = scope_name,
            ordered = is_ordered == true,
            data = loaded,
            created = ms,
            updated = ms,
        }
        if not is_ordered then
            local recs = {}
            for k in pairs(loaded) do
                recs[k] = {
                    version = next_version_id(ms),
                    created = ms,
                    updated = ms,
                    ids = {},
                    metadata = {},
                }
            end
            handle_records[handle] = recs
        end
        store_registry[storage_id] = handle
    end
    return handle
end

local function require_datastore_access()
    if local_mode then
        return
    end
    if (tonumber(game.PlaceId) or 0) == 0 then
        error("You must publish this place to the web to access DataStore.", 0)
    end
    error("rostudio: session DataStore backend is not implemented", 0)
end

function M.GetDataStore(_self, name, scope)
    require_datastore_access()
    return open_store(name, scope, false)
end

function M.GetGlobalDataStore(_self)
    require_datastore_access()
    return open_store("__global", "global", false)
end

function M.GetOrderedDataStore(_self, name, scope)
    require_datastore_access()
    return open_store(name, scope, true)
end

function M.ListDataStoresAsync(_self, prefix, page_size, cursor)
    require_datastore_access()
    local pfx = prefix ~= nil and tostring(prefix) or ""
    local size = validate_page_size(page_size, true)
    local after = (type(cursor) == "string" and cursor ~= "") and cursor or nil

    local aggregated = {}
    for _, handle in pairs(store_registry) do
        local st = handle_state[handle]
        if st and not st.ordered and st.raw_name ~= "__global" then
            local slot = aggregated[st.raw_name]
            if not slot then
                aggregated[st.raw_name] = {
                    name = st.raw_name,
                    created = st.created,
                    updated = st.updated,
                }
            else
                if st.created < slot.created then slot.created = st.created end
                if st.updated > slot.updated then slot.updated = st.updated end
            end
        end
    end

    local entries = {}
    for name, info in pairs(aggregated) do
        if (pfx == "" or string.sub(name, 1, #pfx) == pfx) and (after == nil or name > after) then
            table.insert(entries, info)
        end
    end
    table.sort(entries, function(a, b) return a.name < b.name end)

    return build_cursor_pages("DataStoreListingPages", entries, size, function(e) return e.name end, function(e)
        return instantiate("DataStoreInfo", {
            DataStoreName = e.name,
            CreatedTime = e.created,
            UpdatedTime = e.updated,
        })
    end)
end
"###;
