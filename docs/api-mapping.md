# C API mapping

Which HCL C API functions each area of domino-mcp uses. Keep this file up to date when a tool
starts using another function. To list the functions the code calls:

```text
grep -rhoE "api\(\)\.[A-Za-z0-9_]+" crates --include=*.rs | sort -u
```

The functions are resolved when the runtime library loads (see
[architecture.md](architecture.md#crates)). `runtime_get_capabilities` and `domino-mcp doctor`
report which of the functions in `domino-core/src/capabilities.rs` the installed runtime
exports. A tool whose function is missing fails with `UNSUPPORTED_CAPABILITY`, and the server
keeps running.

## Runtime, identity and text

| Purpose | Functions | Used by |
|---|---|---|
| Initialization and shutdown | `NotesInitExtended`, `NotesTerm` | worker thread |
| Data directory, non-sensitive settings | `OSGetDataDirectory`, `OSGetEnvironmentString` | `runtime_get_info`, `doctor` |
| Effective identity | `SECKFMUserInfo` | `runtime_get_identity`, ACL Manager of new databases |
| Status text | `OSLoadString` | every error (`native_message`) |
| LMBCS ↔ UTF-8 | `OSTranslate`, `OSTranslate32` | all text in and out |
| Memory | `OSMemoryAllocate`, `OSMemoryFree`, `OSMemoryLock`, `OSMemoryUnlock`, `OSMemoryGetSize`, `OSMemFree`, `OSMemGetSize`, `OSLockObject`, `OSUnlockObject` | handle and buffer wrappers (`memory.rs`) |
| Time | `TimeLocalToGM`, `TimeGMToLocalZone`, `TimeDateIncrement`, `TimeConstant` | date/time items, `modified_since` |

## Databases

| Tools | Functions |
|---|---|
| all database-scoped tools | `OSPathNetConstruct` (`server!!path`), `NSFDbOpen`, `NSFDbClose` |
| `database_get_info`, `database_exists` | `NSFDbPathGet`, `NSFDbInfoGet`, `NSFDbInfoParse`, `NSFDbIDGet`, `NSFDbReplicaInfoGet`, `NSFDbModifiedTime`, `NSFDbGetOptions`, `NSFDbSpaceUsage`, `NSFDbIsRemote`, `NSFDbGetMajMinVersion`, `NSFDbMajorMinorVersionGet`, `NSFDbAccessGet` |
| `database_update` (title, template names, options, replication state) | `NSFDbInfoModify`, `NSFDbInfoSet`, `NSFDbSetOptions`, `NSFDbReplicaInfoGet`, `NSFDbReplicaInfoSet` |
| `database_create` | `NSFDbCreate`, `NSFDbStoreACL`, `NSFDbCreateACLFromTemplate` |
| `database_create_from_template`, `database_copy` | `NSFDbCreateAndCopy`, then `NSFDbInfoModify`/`NSFDbInfoSet` for the title |
| `database_delete` | `NSFDbDelete` |
| document enumeration | `NSFDbGetModifiedNoteTable`, `IDScan`, `IDEntries` |

## Access control

| Tools | Functions |
|---|---|
| `acl_get`, `acl_list_entries`, `acl_list_roles` | `NSFDbReadACL`, `ACLEnumEntries`, `ACLGetFlags`, `ACLGetPrivName` |
| `acl_add_entry`, `acl_update_entry`, `acl_remove_entry` | `ACLAddEntry`, `ACLUpdateEntry`, `ACLDeleteEntry`, `NSFDbStoreACL` |
| `acl_create_role`, `acl_delete_role`, `acl_assign_role`, `acl_remove_role` | `ACLSetPrivName`, `ACLUpdateEntry` (`ACL_UPDATE_PRIVILEGES`), `NSFDbStoreACL` |
| `acl_set_uniform_access` | `ACLSetFlags`, `NSFDbStoreACL` |
| `acl_get_effective_access` | `NSFDbGetNamesList`, `NSFBuildNamesList`, `ACLLookupAccess` |
| new databases | `ACLCreate` |

## Documents

| Tools | Functions |
|---|---|
| `document_get`, `document_get_many`, `document_list_items`, `document_get_item` | `NSFNoteOpenExt` (`OPEN_RAW_MIME`), `NSFNoteOpenByUNIDExtended`, `NSFNoteGetInfo`, `NSFItemInfo`, `NSFItemInfoNext`, `NSFItemQuery`, `ODSLength`, `ODSReadMemory`, `ConvertItemToText` (rich text as plain text) |
| `document_create`, `document_update`, `document_set_item`, `document_remove_item` | `NSFNoteCreate`, `NSFItemAppend`, `NSFItemDelete`, `NSFNoteSetInfo`, `NSFNoteUpdateExtended`, `CompoundTextCreate`, `CompoundTextAddTextExt`, `CompoundTextClose`, `CompoundTextDiscard` (rich text from plain text) |
| `document_delete` | `NSFNoteDeleteExtended` |
| `document_compute_with_form` | `NSFNoteComputeWithForm` |
| `document_list_attachments`, `document_read_attachment`, `document_extract_attachment` | `NSFItemInfo` (`$FILE`), `NSFNoteExtractFile`, `NSFNoteExtractWithCallback` |
| `document_add_attachment`, `document_remove_attachment` | `NSFNoteAttachFile`, `NSFNoteDetachFile`, `NSFItemDeleteByBLOCKID` |

## Views, folders and search

| Tools | Functions |
|---|---|
| view lookup by name or alias | `NIFFindDesignNoteExt` |
| `view_list`, `view_get_info`, `view_get_entries`, `view_find_by_key`, `view_refresh` | `NIFOpenCollection`, `NIFUpdateCollection`, `NIFReadEntries`, `NIFFindByKey`, `NIFGetCollectionData`, `NIFCloseCollection` |
| `folder_add_documents`, `folder_remove_documents`, folder counts | `FolderDocAdd`, `FolderDocRemove`, `FolderDocCount`, `IDCreateTable`, `IDInsert`, `IDDestroyTable` |
| `search_formula` | `NSFFormulaCompile` (selection formula), `NSFSearch`, `NSFDbGetNoteInfo` |
| `dql_query`, `dql_explain`, `dql_validate`, `dql_catalog` | `NSFQueryDBExt2`, `NSFQueryDBAddArgs`, `IDScan`, `IDEntries`, `IDIsPresent` |
| `search_fulltext`, `database_ft_index` | `FTOpenSearch`, `FTSearch`, `FTCloseSearch`, `FTIndex`, `FTGetLastIndexTime` |

## Design elements

| Tools | Functions |
|---|---|
| `design_list`, element resolution | `NSFSearch` over the design note classes, `NSFNoteOpenExt` (summary), `NIFFindDesignNoteExt` |
| `design_get` | `NSFNoteOpenExt`, `NSFItemInfoNext`, `NSFNoteVerifySignature` |
| `design_export_dxl`, snapshots, source export | `DXLCreateExporter`, `DXLSetExporterProperty`, `DXLGetExporterProperty`, `DXLExportNote`, `DXLExportIDTable`, `DXLExportWasErrorLogged`, `DXLDeleteExporter` |
| `design_import_dxl`, `design_create`, `design_update`, `design_copy`, `design_restore`, source import, form/view structure tools | `DXLCreateImporter`, `DXLSetImporterProperty`, `DXLGetImporterProperty`, `DXLImport`, `DXLImportWasErrorLogged`, `DXLDeleteImporter` (documents, ACL and database properties set to ignore) |
| UNID restoration after import or restore | `NSFDbGetNoteInfoByUNID`, `NSFNoteCopy`, `NSFNoteSetInfo` (`_NOTE_OID`, `_NOTE_ID`), `NSFNoteUpdateExtended`, `NSFNoteDeleteExtended` (`UPDATE_NOSTUB`) |
| `design_delete` | `NSFNoteDelete` |
| `design_rename` | `NSFItemAppend`, `NSFItemDelete`, `NSFNoteUpdateExtended` |
| `design_get_source`, `design_update_source`, `design_create_resource` | `NSFItemInfoNext`, `NSFItemAppend`, `NSFItemDelete` (CDFILEHEADER/CDFILESEGMENT, CDEVENT/CDBLOBPART, `$ScriptLib`, `$AssistAction` encoded and decoded in `design/cd.rs`), `NSFNoteCreate`, `NSFNoteSetInfo` (`_NOTE_CLASS`), `NSFFormulaDecompile` (formula agents) |
| `design_compile`, `design_validate`, `application_compile`, `application_validate_design`, `agent_compile` | `NSFNoteLSCompileExt` (LotusScript, with an error callback), `NSFFormulaCompile` (formulas) |
| `design_sign`, `agent_enable` with `sign` | `NSFNoteSign`, `NSFNoteSignHotspots`, `NSFNoteVerifySignature` |
| `design_search`, `design_get_dependencies`, `design_get_references`, `application_*` analysis | the export and source functions above. The analysis itself (references, field usage, dependency graph) runs in Rust over the exported DXL and the decoded source. |

## Agents

| Tools | Functions |
|---|---|
| `agent_get_info` | `AgentOpen`, `AgentIsEnabled`, `IsRunAsWebUser`, `AgentClose` |
| `agent_enable`, `agent_disable` | `NSFItemAppend` (`$AssistFlags`), `NSFNoteSign` (optional), `NSFNoteUpdateExtended` |
| `agent_run` (feature `agent_execution`) | `AgentOpen`, `AgentCreateRunContext` (`AGENT_SECURITY_ON`), `AgentRedirectStdout` (`AGENT_REDIR_MEMORY`), `AgentSetTimeExecutionLimit`, `AgentSetDocumentContext`, `IDCreateTable`, `IDInsert`, `AgentRun`, `AgentQueryStdoutBuffer`, `AgentDestroyRunContext`, `AgentClose` |

## Deliberately not used

| Function or feature | Why |
|---|---|
| `NSFComputeStart` / `NSFComputeEvaluate` for arbitrary formulas | Formulas run only as selection formulas (`search_formula`, views) or form formulas (`document_compute_with_form`). Arbitrary formula evaluation with side effects is not offered. |
| `SECKFMSwitchToIDFile`, `SECKFMGetPublicKey`, ID file and key functions | The server uses the configured identity only. It never switches IDs, reads ID contents or handles passwords. |
| `NSFDbStoreACL` with names lists or custom privileges | No impersonation or privilege elevation. Every operation runs as the Notes identity of the workstation. |
| `NSFDbCopyACL` / ACL import through DXL | DXL imports ignore ACLs explicitly. ACL changes go through the `acl_*` tools only. |
| Designer, headless Designer, Java or LotusScript bridges | Not used. Compilation uses `NSFNoteLSCompileExt` and `NSFFormulaCompile`. XPages and Java have no compiler in the C API and are reported as unsupported. |
