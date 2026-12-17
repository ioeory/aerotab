<script lang="ts">
 import {onMount,onDestroy,tick,untrack} from 'svelte';
 import { Sparkles, Plus, Settings, ArrowUp, ArrowDown, Square, Terminal as TerminalIcon, BookOpen, Server, ChevronDown, ChevronRight, X, SlidersHorizontal, Slash, Pencil, Trash2, FileCode2, Globe, ArrowLeftRight } from '@lucide/svelte';
 import AiMarkdown from './ai/AiMarkdown.svelte';
 import HostSelect from './HostSelect.svelte';
 import { profileChoices } from './HostChoiceList.svelte';
 import AiToolActivity from './ai/AiToolActivity.svelte';
 import AiTroubleshoot from './ai/AiTroubleshoot.svelte';
 import {aiPaneLabel,type AiPaneDirectoryEntry} from '../lib/aiPaneDirectory';
 import {aiTroubleshootMessages} from '../lib/aiTroubleshootMessages';
 import type {TroubleshootSeed} from '../lib/aiTroubleshoot';
 import {appendAiEvent,shouldFollowAiScroll,readableAiNotice,readableAiError,type AiPermissionMode,type AiProviderChoice,type AiConfig} from '../lib/ai';
 import type {RpcClient} from '../lib/rpc';
 import {uuidv4} from '../lib/rpc';
 import {i18n} from '../lib/i18n.svelte';
 import { clampMenuToViewport } from '../lib/contextMenuPosition';
 import { isAiCopyShortcut } from '../lib/hotkeys';
 import {boundedTerminalContext,profileContext,noteContext,scriptContext,proxyContext,forwardingContext,contextBytes,pollAi,expandResourceTemplate,type AiTerminalTarget,type AiContext,type AiActivity,type AiMessage,type AiEvent,type McpClientEntry,type McpCatalog} from '../lib/ai';
 import type {SessionMeta,StoredProfile} from '../lib/types';
 import type {NotesSnapshot} from '../lib/notesCore';
 import {getNotesStore} from '../lib/notes.svelte';
 import {applyStoredSettingsToUi} from '../lib/applyStoredSettings';
 import type {SavedScript} from '../lib/scripts';
 import type {ProxyResource,ForwardingRule} from '../lib/networkResources';

 let copyMenu = $state<{x:number; y:number; text:string} | null>(null);
 let copyButton = $state<HTMLButtonElement>();

 function selectedText(root: HTMLElement, target: EventTarget | null): string {
   if (target instanceof HTMLTextAreaElement || target instanceof HTMLInputElement) {
     const { selectionStart, selectionEnd, value } = target;
     return selectionStart !== null && selectionEnd !== null ? value.slice(selectionStart, selectionEnd) : '';
   }
   const selection = window.getSelection();
   return selection && root.contains(selection.anchorNode) && root.contains(selection.focusNode)
     ? selection.toString() : '';
 }

 function copySelection(text: string) {
   void navigator.clipboard.writeText(text).catch(() => {});
 }

 function onCopyShortcut(event: KeyboardEvent) {
   if (!isAiCopyShortcut(event)) return;
   const text = selectedText(event.currentTarget as HTMLElement, event.target);
   if (!text) return;
   event.preventDefault();
   copySelection(text);
 }

 async function openCopyMenu(event: MouseEvent) {
   const text = selectedText(event.currentTarget as HTMLElement, event.target);
   if (!text) return;
   event.preventDefault();
   const menu = { x: event.clientX, y: event.clientY, text };
   copyMenu = menu;
   await tick();
   if (copyMenu?.text !== text || !copyButton) return;
   Object.assign(copyMenu, clampMenuToViewport(menu.x, menu.y, copyButton));
 }

 function dismissPopovers(event: PointerEvent) {
   const path = event.composedPath();
   if (copyMenu && !path.includes(copyButton!)) copyMenu = null;
   if (contextMenuOpen && !path.includes(contextPopover!) && !path.includes(plusButton!)) contextMenuOpen = null;
   if (threadMenuOpen && !path.includes(threadPopover!) && !path.includes(threadButton!)) threadMenuOpen = false;
 }
 interface Props {
   rpc:RpcClient;
   onSettings:()=>void;
   activeSessionId?:string;
   paneDirectory?:readonly AiPaneDirectoryEntry[];
   troubleshootSeed?:TroubleshootSeed;
   onAddIncidentEvidence?:(entry:import('../lib/operationsWorkbench').IncidentEvidence)=>boolean;
   panelVisible?:boolean;
   onAiEnabled?:(enabled:boolean)=>void;
   settingsRev?:number;
 }
 let {rpc,onSettings,activeSessionId,paneDirectory,troubleshootSeed,panelVisible=true,onAiEnabled,settingsRev,onAddIncidentEvidence}:Props=$props();
 let troubleshootOpen=$state(false),troubleshootMounted=$state(false);
 let acceptedSeed=$state<TroubleshootSeed>();
 let lastSettingsRev:number|undefined;
 let observedSettingsRev=false;
 function openTroubleshoot(){
   if(running||sending)return false;
   troubleshootMounted=true;troubleshootOpen=true;return true;
 }
 function isNewSeed(seed:TroubleshootSeed|undefined):seed is TroubleshootSeed{
   return !!seed&&(seed.nonce!==acceptedSeed?.nonce||seed.id!==acceptedSeed?.id);
 }
 function acceptTroubleshootSeed(seed:TroubleshootSeed|undefined){
   if(!isNewSeed(seed))return;
   // Keep the legacy chat and its stop control visible until the request settles.
   if(!openTroubleshoot())return;
   acceptedSeed=seed;
 }
 const pendingSeedMessage=()=>i18n.resolvedLocale==='zh-CN'
   ?'终端内容已暂存。当前对话结束或停止后将打开排障视图。'
   :'Terminal text is queued. Troubleshooting will open after this chat finishes or is stopped.';
 if(typeof window!=='undefined'){
   $effect(()=>{if(panelVisible)acceptTroubleshootSeed(troubleshootSeed);});
   $effect(()=>{
     const rev=settingsRev;
     if(!observedSettingsRev){observedSettingsRev=true;lastSettingsRev=rev;return;}
     if(rev===lastSettingsRev)return;
     lastSettingsRev=rev;
     untrack(()=>void execute(loadProviders));
   });
 }
 let terminalTarget=$state<AiTerminalTarget|null>(null),extraTargets=$state<AiTerminalTarget[]>([]),readAuthorized=$state(false),generationTarget=$state<AiTerminalTarget|null>(null),generationExtraTargets=$state<AiTerminalTarget[]>([]);
 let targetInitialized=false;
 let mode=$state<AiPermissionMode>('confirm'),autoApproved=$state(false),autoConfirm=$state(false),permissionChanging=$state(false),advanced=$state(false),bindingOpen=$state(false);
 let providers=$state<AiProviderChoice[]>([]),providerId=$state(''),model=$state(''),models=$state<string[]>([]),enabled=$state<boolean|null>(null);let modelEpoch=0;let pendingSendCompletion:Promise<void>|undefined;let finishPendingSend:(()=>void)|undefined;
 let configEpoch=0;
 let providerDefault:string|null|undefined;
 let destinationReady=$state(false);
 function troubleshootDestination(){
   const provider=destinationReady?providers.find(p=>p.id===providerId):undefined;
   return {providerId:provider?.id??'',model,endpoint:provider?.apiBase??'',enabled:enabled===true};
 }
 async function loadProviders(){
   const token=++configEpoch;
   destinationReady=false;
   const configRequest=Promise.resolve(rpc.call<{config:AiConfig}>('ai.config.get')).then(({config})=>{
     if(destroyed||token!==configEpoch)return;
     enabled=config.enabled;
     onAiEnabled?.(enabled);
   });
   const providerRequest=Promise.resolve(rpc.call<{providers:AiProviderChoice[];defaultProviderId:string|null}>('ai.providers.list')).then(list=>{
     if(destroyed||token!==configEpoch)return;
     const previous=providers.find(p=>p.id===providerId);
     const defaultChanged=providerDefault!==list.defaultProviderId;
     providerDefault=list.defaultProviderId;
     providers=list.providers.filter(p=>p.enabled);
     const retained=providers.find(p=>p.id===providerId);
     const provider=(!defaultChanged&&retained)||providers.find(p=>p.id===providerDefault)||providers[0];
     if(!previous||provider?.id!==previous.id||provider.apiBase!==previous.apiBase||provider.model!==previous.model){
       // The saved model/base are usable before optional catalog discovery finishes.
       void loadProviderModels(provider?.id??'');
     }
   });
   await Promise.all([configRequest,providerRequest]);
   if(!destroyed&&token===configEpoch)destinationReady=true;
 }
 async function selectProvider(id:string){if(destroyed||running||sending)return;await loadProviderModels(id);}
 async function loadProviderModels(id:string){providerId=id;const provider=providers.find(p=>p.id===id);model=provider?.model??'';models=model?[model]:[];const token=++modelEpoch;if(!id)return;try{const r=await rpc.call<{models:string[]}>('ai.providers.models',{id});if(!destroyed&&token===modelEpoch&&providerId===id)models=[...new Set([model,...r.models].filter(Boolean))];}catch(e){if(!destroyed&&token===modelEpoch&&providerId===id)error=String(e);}}
 function selectModel(value:string){if(destroyed||running||sending)return;model=value;}
 async function changeMode(next:AiPermissionMode){if(permissionChanging)return;permissionChanging=true;try{if(running||sending)await stop();if(sending)return;autoApproved=false;autoConfirm=false;if(next==='auto'){mode='confirm';autoConfirm=true;}else mode=next;}catch{}finally{permissionChanging=false;}}
 function confirmAuto(){if(running||sending||!terminalTarget||!readAuthorized)return;mode='auto';autoApproved=true;autoConfirm=false;}
 async function revokeTerminal(){if(permissionChanging)return;permissionChanging=true;try{if(running||sending)await stop();if(sending)return;readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';}catch{}finally{permissionChanging=false;}}
 let conversation=$state(uuidv4()),messages=$state<AiMessage[]>([]),message=$state(''),context=$state<AiContext[]>([]),events=$state<AiEvent[]>([]),generation=$state(''),running=$state(false),error=$state(''),status=$state(''),sessions=$state<SessionMeta[]>([]),profiles=$state<StoredProfile[]>([]),notes=$state<NotesSnapshot>({notes:[],folders:[],revision:0}),scripts=$state<SavedScript[]>([]),proxies=$state<ProxyResource[]>([]),forwardingRules=$state<ForwardingRule[]>([]),kind=$state<'terminal'|'notes'|'profile'>('terminal'),selected=$state(''),lines=$state(100),clients=$state<McpClientEntry[]>([]),selectedClients=$state<string[]>([]),catalogs=$state<Record<string,McpCatalog>>({}),templateArgs=$state<Record<string,string>>({}),promptArgs=$state('{}'),resolved=$state<string[]>([]),approving=$state<string[]>([]);
 let feed=$state<HTMLDivElement>();let followLatest=$state(true);
 function trackScroll(){if(feed)followLatest=shouldFollowAiScroll(feed);}
 async function followFeed(){if(!feed)return;await tick();if(feed&&followLatest)feed.scrollTop=feed.scrollHeight;}
 function jumpLatest(){followLatest=true;void followFeed();}
 type ChatThread = { id:string; title:string; customTitle?:string; updatedAt?:number; messages:AiMessage[]; context:AiContext[]; terminalTarget:AiTerminalTarget|null; extraTargets:AiTerminalTarget[]; readAuthorized:boolean; mode:AiPermissionMode; autoApproved:boolean };
 const THREADS_KEY='aerotab.ai.threads.v1';
 let threads=$state<ChatThread[]>([]),threadMenuOpen=$state(false),editingThreadId=$state<string|null>(null),editingThreadTitle=$state('');
 type ContextMenuTab='root'|'notes'|'hosts'|'terminal'|'scripts'|'proxies'|'forwarding'|'slash';
 type MentionCategory='notes'|'terminal'|'hosts'|'scripts'|'proxies'|'forwarding';
 const MENTION_TABS:MentionCategory[]=['notes','terminal','hosts','scripts','proxies','forwarding'];
 let contextMenuOpen=$state<ContextMenuTab|null>(null),mentionQuery=$state(''),mentionTrigger=$state<'@'|'/'|null>(null),mentionRange=$state<{start:number;end:number}|null>(null),activeMenuIndex=$state(0);
 let contextPopover=$state<HTMLDivElement>(),menuListEl=$state<HTMLDivElement>(),composerEl=$state<HTMLTextAreaElement>(),plusButton=$state<HTMLButtonElement>(),threadPopover=$state<HTMLDivElement>(),threadButton=$state<HTMLButtonElement>();
 let composerHeight=$state(68);
 function startComposerResize(event:PointerEvent){
   if(event.button!==0)return;
   event.preventDefault();
   const startY=event.clientY,startH=composerHeight;
   const move=(e:PointerEvent)=>{composerHeight=Math.max(48,Math.min(360,startH+(startY-e.clientY)));};
   const stopDrag=()=>{window.removeEventListener('pointermove',move);window.removeEventListener('pointerup',stopDrag);window.removeEventListener('pointercancel',stopDrag);};
   window.addEventListener('pointermove',move);
   window.addEventListener('pointerup',stopDrag);
   window.addEventListener('pointercancel',stopDrag);
 }
 function threadTitle(list:AiMessage[],ctx:AiContext[],customTitle?:string){
   if(customTitle?.trim())return customTitle.trim();
   const first=list.find(m=>m.role==='user')?.content.trim();
   if(first)return first.length>36?`${first.slice(0,36)}…`:first;
   if(ctx.length)return ctx[0]!.label;
   return t('untitledChat');
 }
 function persistThreads(){
   if(typeof localStorage==='undefined')return;
   try{
     const sanitized=threads.slice(0,30).map(item=>({...item,readAuthorized:false,autoApproved:false}));
     localStorage.setItem(THREADS_KEY,JSON.stringify({activeId:conversation,threads:sanitized}));
   }catch{}
 }
 function loadPersistedThreads(){
   if(typeof localStorage==='undefined')return;
   try{
     const raw=localStorage.getItem(THREADS_KEY);
     if(!raw)return;
     const parsed=JSON.parse(raw) as {activeId?:string;threads?:ChatThread[]};
     if(!Array.isArray(parsed?.threads))return;
     threads=parsed.threads.filter(item=>item&&typeof item.id==='string'&&Array.isArray(item.messages)).slice(0,30).map(item=>({...item,readAuthorized:false,autoApproved:false,extraTargets:Array.isArray(item.extraTargets)?item.extraTargets:[]}));
     if(!messages.length&&!context.length&&parsed.activeId){
       const active=threads.find(item=>item.id===parsed.activeId);
       if(active){
         conversation=active.id;messages=JSON.parse(JSON.stringify(active.messages));context=JSON.parse(JSON.stringify(active.context));
         terminalTarget=active.terminalTarget?{...active.terminalTarget}:null;extraTargets=active.extraTargets.map(x=>({...x}));
         mode=active.mode??'confirm';readAuthorized=false;autoApproved=false;
       }
     }
   }catch{}
 }
 function saveCurrentThread(){
   if(!messages.length&&!context.length)return;
   const existing=threads.find(item=>item.id===conversation);
   const snap:ChatThread={id:conversation,title:threadTitle(messages,context,existing?.customTitle),customTitle:existing?.customTitle,updatedAt:Date.now(),messages:JSON.parse(JSON.stringify(messages)),context:JSON.parse(JSON.stringify(context)),terminalTarget:terminalTarget?{...terminalTarget}:null,extraTargets:extraTargets.map(x=>({...x})),readAuthorized,mode,autoApproved};
   const idx=threads.findIndex(item=>item.id===conversation);
   if(idx>=0)threads[idx]=snap;else threads=[snap,...threads];
   persistThreads();
 }
 function switchThread(id:string){
   if(running||sending||permissionChanging)return;
   if(id===conversation){threadMenuOpen=false;return;}
   saveCurrentThread();
   const target=threads.find(item=>item.id===id);if(!target)return;
   conversation=target.id;messages=JSON.parse(JSON.stringify(target.messages));context=JSON.parse(JSON.stringify(target.context));
   terminalTarget=target.terminalTarget?{...target.terminalTarget}:null;extraTargets=target.extraTargets.map(x=>({...x}));
   readAuthorized=target.readAuthorized;mode=target.mode;autoApproved=target.autoApproved;
   autoConfirm=false;generation='';events=[];error='';status='';followLatest=true;threadMenuOpen=false;editingThreadId=null;
   persistThreads();
 }
 function startRenameThread(item:ChatThread){
   editingThreadId=item.id;
   editingThreadTitle=item.customTitle??item.title;
 }
 function commitRenameThread(id:string){
   const next=editingThreadTitle.trim();
   threads=threads.map(item=>item.id===id?{...item,customTitle:next||undefined,title:next||threadTitle(item.messages,item.context)}:item);
   editingThreadId=null;
   persistThreads();
 }
 function closeThread(id:string){
   if(running||sending)return;
   threads=threads.filter(item=>item.id!==id);
   if(id===conversation){
     if(threads.length){
       const next=threads[0]!;
       conversation=next.id;messages=JSON.parse(JSON.stringify(next.messages));context=JSON.parse(JSON.stringify(next.context));
       terminalTarget=next.terminalTarget?{...next.terminalTarget}:null;extraTargets=next.extraTargets.map(x=>({...x}));
       readAuthorized=next.readAuthorized;mode=next.mode;autoApproved=next.autoApproved;
       autoConfirm=false;generation='';events=[];error='';status='';followLatest=true;
     }else{
       readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';generationTarget=null;generationExtraTargets=[];extraTargets=[];followLatest=true;messages=[];events=[];context=[];conversation=uuidv4();error='';status='';
     }
   }
   persistThreads();
 }
 function clearAllThreads(){
   if(running||sending)return;
   threads=[];editingThreadId=null;
   readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';generationTarget=null;generationExtraTargets=[];extraTargets=[];followLatest=true;messages=[];events=[];context=[];conversation=uuidv4();error='';status='';threadMenuOpen=false;
   persistThreads();
 }
 function toggleExtraTarget(session:SessionMeta){
   if(running||sending||permissionChanging)return;
   if(extraTargets.some(s=>s.id===session.id))extraTargets=extraTargets.filter(s=>s.id!==session.id);
   else extraTargets=[...extraTargets,{id:session.id,title:session.title}];
 }
 function closeContextMenu(){
   contextMenuOpen=null;mentionTrigger=null;mentionQuery='';mentionRange=null;activeMenuIndex=0;
 }
 function openContextMenu(tab:ContextMenuTab='root'){
   contextMenuOpen=contextMenuOpen===tab&&tab==='root'?null:tab;
   mentionQuery='';activeMenuIndex=0;
   if(contextMenuOpen)void execute(refresh);
 }
 function switchMentionCategory(delta:number){
   if(!contextMenuOpen||contextMenuOpen==='root'||contextMenuOpen==='slash')return;
   const idx=MENTION_TABS.indexOf(contextMenuOpen);
   if(idx<0)return;
   contextMenuOpen=MENTION_TABS[(idx+delta+MENTION_TABS.length)%MENTION_TABS.length]!;
   activeMenuIndex=0;
 }
 async function completeMentionInline(label?:string){
   if(mentionTrigger==='@'&&label){
     const token=`@${label}`;
     if(mentionRange){
       const before=message.slice(0,mentionRange.start);
       const after=message.slice(mentionRange.end);
       const pad=after.startsWith(' ')||after.startsWith('\n')?'':' ';
       message=`${before}${token}${pad}${after}`;
       const nextCaret=before.length+token.length+pad.length;
       closeContextMenu();
       await tick();
       if(composerEl){composerEl.focus();composerEl.setSelectionRange(nextCaret,nextCaret);}
       return token;
     }
     const idx=message.lastIndexOf('@');
     if(idx>=0){
       message=`${message.slice(0,idx)}${token} `;
       closeContextMenu();
       await tick();
       if(composerEl){composerEl.focus();composerEl.setSelectionRange(message.length,message.length);}
       return token;
     }
   }else if(mentionTrigger==='/'){
     const idx=message.lastIndexOf('/');
     if(idx>=0)message=message.slice(0,idx).trimEnd();
   }
   closeContextMenu();
   return undefined;
 }
 function pushContextItem(item:AiContext,token?:string){
   const next:AiContext=token?{...item,mentionToken:token}:item;
   if(!context.some(c=>c.kind===next.kind&&c.id===next.id))context=[...context,next];
   else if(token)context=context.map(c=>c.kind===next.kind&&c.id===next.id?{...c,mentionToken:token}:c);
 }
 async function attachNoteItem(note:NotesSnapshot['notes'][number]){
   const token=await completeMentionInline(note.title);
   pushContextItem(noteContext(note),token);
 }
 async function attachHostItem(profile:StoredProfile){
   const token=await completeMentionInline(profile.name);
   pushContextItem(profileContext(profile),token);
 }
 async function attachScriptItem(script:SavedScript){
   const token=await completeMentionInline(script.name);
   pushContextItem(scriptContext(script),token);
 }
 async function attachProxyItem(proxy:ProxyResource){
   const token=await completeMentionInline(proxy.name);
   pushContextItem(proxyContext(proxy),token);
 }
 async function attachForwardingItem(rule:ForwardingRule){
   const token=await completeMentionInline(rule.name);
   pushContextItem(forwardingContext(rule),token);
 }
 async function attachTerminalItem(session:SessionMeta){
   const r=await rpc.call<{text:string}>('terminal.exportText',{id:session.id});
   const label=paneLabel(session);
   const token=await completeMentionInline(label);
   pushContextItem(boundedTerminalContext(session.id,session.title,r.text,lines),token);
   // Explicit user selection in @ / + menu also binds and authorizes the live terminal(s) for AI tools.
   if(!running&&!sending&&!permissionChanging){
     targetInitialized=true;
     if(!terminalTarget||!sessions.some(s=>s.id===terminalTarget!.id)){
       terminalTarget={id:session.id,title:session.title};
       readAuthorized=true;
     }else{
       readAuthorized=true;
       if(session.id!==terminalTarget.id&&!extraTargets.some(e=>e.id===session.id)){
         extraTargets=[...extraTargets,{id:session.id,title:session.title}];
       }
     }
   }
 }
 function runSlashCommand(cmd:'clear'|'troubleshoot'|'bind'){
   void completeMentionInline();
   if(cmd==='clear')void newConversation();
   else if(cmd==='troubleshoot')openTroubleshoot();
   else if(cmd==='bind')void execute(selectCurrentPane);
 }
 function onComposerInput(){
   const caret=composerEl?.selectionStart??message.length;
   const prefix=message.slice(0,caret);
   const match=prefix.match(/(?:^|\s)(@([^\s@]*))$/);
   if(match){
     const fullToken=match[1]??'@';
     mentionTrigger='@';mentionQuery=match[2]??'';
     mentionRange={start:caret-fullToken.length,end:caret};
     activeMenuIndex=0;
     if(!contextMenuOpen||contextMenuOpen==='root'||contextMenuOpen==='slash'){contextMenuOpen='notes';void execute(refresh);}
     return;
   }
   const slash=prefix.match(/^(\/([^\s]*))$/);
   if(slash){
     mentionTrigger='/';mentionQuery=slash[2]??'';
     mentionRange={start:0,end:caret};
     activeMenuIndex=0;
     contextMenuOpen='slash';
     return;
   }
   if(mentionTrigger){closeContextMenu();}
 }
 function filteredNotes(){
   const q=mentionQuery.trim().toLowerCase();
   return notes.notes.filter(n=>!q||n.title.toLowerCase().includes(q)||n.markdown.toLowerCase().includes(q)).slice(0,30);
 }
 function filteredHosts(){
   const q=mentionQuery.trim().toLowerCase();
   return profileChoices(profiles).filter(c=>!q||c.label.toLowerCase().includes(q)||(c.detail??'').toLowerCase().includes(q)).slice(0,30);
 }
 function filteredTerminals(){
   const q=mentionQuery.trim().toLowerCase();
   return sessions.filter(s=>!q||paneLabel(s).toLowerCase().includes(q)).slice(0,30);
 }
 function filteredScripts(){
   const q=mentionQuery.trim().toLowerCase();
   return scripts.filter(s=>!q||s.name.toLowerCase().includes(q)||s.description.toLowerCase().includes(q)).slice(0,30);
 }
 function filteredProxies(){
   const q=mentionQuery.trim().toLowerCase();
   return proxies.filter(p=>!q||p.name.toLowerCase().includes(q)).slice(0,30);
 }
 function filteredForwarding(){
   const q=mentionQuery.trim().toLowerCase();
   return forwardingRules.filter(r=>!q||r.name.toLowerCase().includes(q)||r.target_host.toLowerCase().includes(q)).slice(0,30);
 }
 function activeSlashItems():('clear'|'troubleshoot'|'bind')[]{
   const q=mentionQuery.trim().toLowerCase();
   const items:('clear'|'troubleshoot'|'bind')[]=currentPane()?['clear','troubleshoot','bind']:['clear','troubleshoot'];
   return items.filter(cmd=>!q||cmd.includes(q));
 }
 function activeMenuCount():number{
   if(contextMenuOpen==='notes')return filteredNotes().length;
   if(contextMenuOpen==='hosts')return filteredHosts().length;
   if(contextMenuOpen==='terminal')return filteredTerminals().length;
   if(contextMenuOpen==='scripts')return filteredScripts().length;
   if(contextMenuOpen==='proxies')return filteredProxies().length;
   if(contextMenuOpen==='forwarding')return filteredForwarding().length;
   if(contextMenuOpen==='slash')return activeSlashItems().length;
   return 0;
 }
 function scrollActiveMenuOption(){
   void tick().then(()=>{
     const el=menuListEl?.querySelector<HTMLElement>('[data-menu-active="true"]');
     el?.scrollIntoView({block:'nearest'});
   });
 }
 function selectActiveMenuItem(){
   const idx=activeMenuIndex;
   if(contextMenuOpen==='notes'){const item=filteredNotes()[idx];if(item)void attachNoteItem(item);}
   else if(contextMenuOpen==='hosts'){const choice=filteredHosts()[idx];const p=choice?profiles.find(x=>x.id===choice.id):undefined;if(p)void attachHostItem(p);}
   else if(contextMenuOpen==='terminal'){const item=filteredTerminals()[idx];if(item)void execute(()=>attachTerminalItem(item));}
   else if(contextMenuOpen==='scripts'){const item=filteredScripts()[idx];if(item)void attachScriptItem(item);}
   else if(contextMenuOpen==='proxies'){const item=filteredProxies()[idx];if(item)void attachProxyItem(item);}
   else if(contextMenuOpen==='forwarding'){const item=filteredForwarding()[idx];if(item)void attachForwardingItem(item);}
   else if(contextMenuOpen==='slash'){const cmd=activeSlashItems()[idx];if(cmd)runSlashCommand(cmd);}
 }
 function handleMenuKeydown(event:KeyboardEvent,inSearch=false):boolean{
   if(event.isComposing||event.keyCode===229)return false;
   if(!contextMenuOpen||contextMenuOpen==='root')return false;
   if(event.key==='Escape'){event.preventDefault();closeContextMenu();return true;}
   const count=activeMenuCount();
   if(event.key==='ArrowDown'){
     event.preventDefault();
     if(count>0){activeMenuIndex=(activeMenuIndex+1)%count;scrollActiveMenuOption();}
     return true;
   }
   if(event.key==='ArrowUp'){
     event.preventDefault();
     if(count>0){activeMenuIndex=(activeMenuIndex-1+count)%count;scrollActiveMenuOption();}
     return true;
   }
   if(event.key==='Tab'&&contextMenuOpen!=='slash'){
     event.preventDefault();
     switchMentionCategory(event.shiftKey?-1:1);
     return true;
   }
   if((event.key==='ArrowRight'||event.key==='ArrowLeft')&&contextMenuOpen!=='slash'&&(inSearch?mentionQuery==='':mentionQuery==='')){
     event.preventDefault();
     switchMentionCategory(event.key==='ArrowRight'?1:-1);
     return true;
   }
   if(event.key==='Enter'&&!event.shiftKey){
     event.preventDefault();
     if(count>0)selectActiveMenuItem();
     return true;
   }
   return false;
 }
 function onComposerKeydown(event:KeyboardEvent){
   if(event.isComposing||event.keyCode===229)return;
   if(handleMenuKeydown(event,false))return;
   if(event.key==='Escape'&&contextMenuOpen){event.preventDefault();closeContextMenu();return;}
   if(event.key==='Enter'&&!event.shiftKey){event.preventDefault();void execute(send);}
 }
 let timer:ReturnType<typeof setTimeout>|undefined;let destroyed=false;let cursor=0;let epoch=0;let sending=$state(false);
 const t=(k:string)=>i18n.t(`ai.${k}`);
 const paneText=()=>i18n.resolvedLocale==='zh-CN'
   ?{current:'当前窗格',useCurrent:'绑定当前窗格',unassociated:'未关联窗格的会话',unavailable:'会话不可用'}
   :{current:'Current pane',useCurrent:'Bind current pane',unassociated:'Sessions without a pane',unavailable:'Session unavailable'};
 function paneLabel(target:AiTerminalTarget){return aiPaneLabel(target,paneDirectory??[],i18n.resolvedLocale);}
 function paneTitle(target:AiTerminalTarget){return `${paneLabel(target)} (${target.id})`;}
 function displayActivity(activity:AiActivity){
   return activity.target?{...activity,target:{...activity.target,title:paneLabel(activity.target)}}:activity;
 }
 function currentPane(){
   return paneDirectory?paneDirectory.find(p=>p.active):sessions.find(s=>s.id===activeSessionId);
 }
 function paneChoiceLabel(session:AiTerminalTarget){
   const label=paneLabel(session);
   return currentPane()?.id===session.id?`${label} · ${paneText().current}`:label;
 }
 function terminalChoices(){
   const live=new Map(sessions.map(s=>[s.id,s]));
   const associated=(paneDirectory??[]).flatMap(pane=>{
     const session=live.get(pane.id);
     if(!session)return [];
     live.delete(pane.id);
     return [session];
   });
   return {associated,unassociated:[...live.values()]};
 }
 async function selectCurrentPane(){
   const id=currentPane()?.id;
   if(!id||running||sending||permissionChanging)return;
   await refreshSessions();
   if(currentPane()?.id!==id)return;
   if(!sessions.some(s=>s.id===id))throw Error(t('terminalUnavailable'));
   selectTerminal(id);
 }
 async function execute(fn:()=>Promise<unknown>){try{error='';await fn();}catch(e){error=`${t('failed')}: ${readableAiError((e as Error).message,t)}`;}}
 let sessionRefresh:Promise<void>|undefined;
 async function refreshSessions(){
   if(sessionRefresh)return sessionRefresh;
   const initialId=targetInitialized?undefined:activeSessionId;
   sessionRefresh=(async()=>{
     let list:SessionMeta[];
     try{list=await rpc.call<SessionMeta[]>('session.list');}
     catch(e){targetInitialized=true;throw e;}
     if(destroyed)return;
     sessions=list;
     // Only the initial exact ID can be suggested, never another matching title or pane.
     if(!targetInitialized){targetInitialized=true;const s=list.find(s=>s.id===initialId);if(s)terminalTarget={id:s.id,title:s.title};}
     extraTargets=extraTargets.filter(t=>list.some(s=>s.id===t.id));
     if(terminalTarget&&!list.some(s=>s.id===terminalTarget!.id)){
       if(running||sending)await stop();
       if(!sending){readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';}
     }
   })().finally(()=>{sessionRefresh=undefined;});
   return sessionRefresh;
 }
 async function refresh(){
   await Promise.all([refreshSessions(),(async()=>{
     const [p,n,c,sc,pr,fw]=await Promise.allSettled([
       rpc.call<StoredProfile[]>('profile.list'),
       rpc.call<NotesSnapshot>('notes.list'),
       rpc.call<McpClientEntry[]>('ai.mcp.list'),
       rpc.call<SavedScript[]>('scripts.list'),
       rpc.call<ProxyResource[]>('proxy.list'),
       rpc.call<ForwardingRule[]>('forwarding.list'),
     ]);
     if(p.status==='fulfilled')profiles=p.value;
     if(n.status==='fulfilled')notes=n.value;
     if(c.status==='fulfilled')clients=c.value;
     if(sc.status==='fulfilled')scripts=sc.value;
     if(pr.status==='fulfilled')proxies=pr.value;
     if(fw.status==='fulfilled')forwardingRules=fw.value;
   })()]);
 }
 function openBinding(){bindingOpen=!bindingOpen;if(bindingOpen&&!running&&!sending)void execute(refreshSessions);}
 function selectTerminal(id:string){
   if(running||sending||permissionChanging)return;
   const s=sessions.find(s=>s.id===id);
   if(id&&!s)return;
   readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';targetInitialized=true;terminalTarget=s?{id:s.id,title:s.title}:null;
 }
 function authorizeTerminal(allow:boolean){if(!allow){void revokeTerminal();return;}if(running||sending)return;readAuthorized=allow&&!!terminalTarget&&sessions.some(s=>s.id===terminalTarget!.id);}
 async function attach(){if(!selected)return;if(kind==='terminal'){const id=selected;const s=sessions.find(s=>s.id===id);if(!s)throw Error(t('terminalUnavailable'));const r=await rpc.call<{text:string}>('terminal.exportText',{id});context=[...context,boundedTerminalContext(id,s.title,r.text,lines)];}else if(kind==='notes'){const n=notes.notes.find(n=>n.id===selected);if(n)context=[...context,{kind:'notes',id:n.id,label:n.title,text:n.markdown}];}else{const p=profiles.find(p=>p.id===selected);if(p)context=[...context,profileContext(p)];}}
 function current(token:number,session:string){return !destroyed&&token===epoch&&session===conversation;}
 async function stop(id=generation){const token=++epoch;clearTimeout(timer);if(!id){if(sending&&pendingSendCompletion){await pendingSendCompletion;if(generation&&running)throw Error(t('permissionLocked'));if(!generation)running=false;}else running=false;status=t('canceled');return;}running=true;try{await rpc.call('ai.stop',{id});if(token===epoch){const last=messages.at(-1);if(last?.role==='assistant')appendAiEvent(last,{type:'canceled'});generation='';running=false;status=t('canceled');}}catch(e){if(token===epoch){running=true;error=`${t('failed')}: ${readableAiError((e as Error).message,t)}`;}throw e;}}
 async function newConversation(){try{if(generation)await stop();else void stop();}catch{return;}saveCurrentThread();readAuthorized=false;autoApproved=false;autoConfirm=false;mode='confirm';generationTarget=null;generationExtraTargets=[];extraTargets=[];followLatest=true;messages=[];events=[];context=[];conversation=uuidv4();error='';status='';contextMenuOpen=null;threadMenuOpen=false;}
 async function syncUpdatedNote(noteId:string,autoAttach=false){
   try{
     const store=getNotesStore(rpc);
     await store.refresh();
     notes=store.snapshot;
     const updated=notes.notes.find(n=>n.id===noteId);
     if(updated){
       if(context.some(c=>c.kind==='notes'&&c.id===noteId)){
         context=context.map(c=>c.kind==='notes'&&c.id===noteId?noteContext(updated):c);
       }else if(autoAttach){
         context=[...context,noteContext(updated)];
       }
     }
   }catch{/* optional */}
 }
 async function syncUpdatedResource(kind:string){
   try{
     if(kind==='script'){
       scripts=await rpc.call<SavedScript[]>('scripts.list');
       if(typeof document!=='undefined')document.dispatchEvent(new CustomEvent('aerotab:scripts-changed'));
     }else if(kind==='proxy'){
       proxies=await rpc.call<ProxyResource[]>('proxy.list');
       if(typeof document!=='undefined')document.dispatchEvent(new CustomEvent('aerotab:proxies-changed'));
     }else if(kind==='forwarding'){
       forwardingRules=await rpc.call<ForwardingRule[]>('forwarding.list');
       if(typeof document!=='undefined')document.dispatchEvent(new CustomEvent('aerotab:forwarding-changed'));
     }else if(kind==='setting'){
       await applyStoredSettingsToUi(rpc);
     }
   }catch{/* optional */}
 }
 async function poll(id:string,token:number,session:string){try{const r=await pollAi(rpc,id,cursor);if(!current(token,session))return;cursor=r.cursor;for(const event of r.events){const last=messages.at(-1);if(last?.role==='assistant')appendAiEvent(last,event,approvalTarget(event));if(event.type!=='delta'){events.push(event);if(event.type==='result'&&event.allowed!==false&&event.result&&typeof event.result==='object'){const res=event.result as Record<string,unknown>;if(res.saved===true&&typeof res.noteId==='string'){void syncUpdatedNote(res.noteId as string,res.created===true);}if(res.saved===true&&typeof res.resourceKind==='string'){void syncUpdatedResource(res.resourceKind as string);}}if(event.type==='error')error=readableAiError(event.message??t('failed'),t);if(event.type==='canceled')status=t('canceled');if(event.type==='done')status=t('done');}}void followFeed();if(r.done){running=false;saveCurrentThread();return;}if(current(token,session))timer=setTimeout(()=>void poll(id,token,session),100);}catch(e){if(current(token,session)){const message=readableAiError((e as Error).message,t);error=message;running=true;try{await stop(id);}catch(stopError){error=`${message}; ${t('failed')}: ${(stopError as Error).message}`;}}}}
 async function send(){
   const text=message.trim();if(!text||running||sending||troubleshootOpen||destroyed||enabled===false)return;
   // Lock synchronously, before the first await. A pending canceled request keeps
   // sending locked until its generation ID arrives and can be stopped.
   sending=true;generation='';pendingSendCompletion=new Promise(resolve=>finishPendingSend=resolve);running=true;events=[];resolved=[];const token=++epoch;const session=conversation;
   generationTarget=readAuthorized&&terminalTarget&&sessions.some(s=>s.id===terminalTarget!.id)?{...terminalTarget}:null;
   generationExtraTargets=generationTarget?extraTargets.filter(t=>t.id!==generationTarget!.id&&sessions.some(s=>s.id===t.id)):[];
   const history=messages.map(({role,content})=>({role,content}));const serializedContext=context.map(({kind:k,id:cid,label,text:ctext})=>({kind:k,id:cid,label,text:ctext}));const request={conversationId:session,message:text,history,context:serializedContext,clients:[...selectedClients],...(providerId?{providerId,model}:{}),...(generationTarget?{terminal:{sessionId:generationTarget.id,readAuthorized:true,mode,autoApproved:mode==='auto'&&autoApproved}}:{}),...(generationExtraTargets.length?{terminals:generationExtraTargets.map(t=>({sessionId:t.id,readAuthorized:true,mode,autoApproved:mode==='auto'&&autoApproved}))}:{})};
   try{
     const r=await rpc.call<{id:string}>('ai.send',request);
     if(!current(token,session)){generation=r.id;running=true;await stop();return;}
     generation=r.id;cursor=0;events=[];resolved=[];status=t('running');message='';messages.push({role:'user',content:text},{role:'assistant',content:''});saveCurrentThread();void poll(r.id,token,session);
   }catch(e){if(current(token,session)){running=false;throw e;}}
   finally{sending=false;finishPendingSend?.();finishPendingSend=undefined;pendingSendCompletion=undefined;}
 }
 async function approve(event:AiEvent,allow:boolean){if(sending||!generation||!event.call||!event.approvalId||resolved.includes(event.approvalId)||approving.includes(event.approvalId))return;const token=epoch;const session=conversation;approving.push(event.approvalId);try{await rpc.call('ai.approve',{id:generation,conversationId:conversation,approvalId:event.approvalId,call:JSON.parse(JSON.stringify(event.call)),allow});if(current(token,session)){resolved.push(event.approvalId);const activity=messages.at(-1)?.parts?.find(p=>p.type==='activity'&&p.call.id===event.call?.id);if(activity?.type==='activity'&&activity.state==='approval')activity.state=allow?'approved':'denied';}}finally{approving=approving.filter(id=>id!==event.approvalId);}}
 function approvalTarget(event:AiEvent){
   if(!['terminal_read','terminal_wait','terminal_input','terminal_interrupt'].includes(event.call?.name??''))return null;
   const sid=typeof event.call?.arguments?.sessionId==='string'?event.call.arguments.sessionId:'';
   if(sid){
     const match=[generationTarget,...generationExtraTargets].find(t=>t?.id===sid)??sessions.find(s=>s.id===sid);
     if(match)return {id:match.id,title:match.title};
   }
   return generationTarget;
 }
 function approvalSource(event:AiEvent){const tool=events.find(e=>e.type==='tool'&&e.call?.id===event.call?.id);return tool?`${tool.client??''} / ${tool.tool??event.call?.name}`:event.call?.name??'';}
 async function connect(id:string){catalogs[id]=await rpc.call('ai.mcp.connect',{id});}
 async function resource(id:string,uri:string){const data=await rpc.call('ai.mcp.readResource',{id,params:{uri}});context.push({kind:'resource',id:`${id}:${uri}`,label:uri,text:JSON.stringify(data,null,2)});}
 async function templateResource(id:string,uriTemplate:string){const params=JSON.parse(templateArgs[`${id}:${uriTemplate}`]??'{}');await resource(id,expandResourceTemplate(uriTemplate,params));}
 async function prompt(id:string,name:string){const data=await rpc.call('ai.mcp.getPrompt',{id,params:{name,arguments:JSON.parse(promptArgs)}});context.push({kind:'prompt',id:`${id}:${name}`,label:name,text:JSON.stringify(data,null,2)});}
 onMount(()=>{loadPersistedThreads();void execute(refresh);void execute(loadProviders);});onDestroy(()=>{destroyed=true;saveCurrentThread();void stop().catch(()=>{});});
</script>
{#snippet terminalOptions()}
 {@const choices=terminalChoices()}
 {#each choices.associated as session (session.id)}<option value={session.id} title={paneTitle(session)}>{paneChoiceLabel(session)}</option>{/each}
 {#if choices.unassociated.length}<optgroup label={paneText().unassociated}>
  {#each choices.unassociated as session (session.id)}<option value={session.id} title={paneTitle(session)}>{paneChoiceLabel(session)}</option>{/each}
 </optgroup>{/if}
{/snippet}
<svelte:window onpointerdown={dismissPopovers} onblur={() => { copyMenu = null; closeContextMenu(); threadMenuOpen = false; }}
 onkeydown={event => { if (event.key === 'Escape' && !event.isComposing) { copyMenu = null; closeContextMenu(); threadMenuOpen = false; } }}/>
<!-- svelte-ignore a11y_no_noninteractive_element_interactions (delegate copy shortcuts for selectable text and fields) -->
<div class="chat" role="region" aria-label={t('title')} tabindex="-1"
 data-aerotab-focus-zone="" data-aerotab-ai-panel=""
 onkeydown={onCopyShortcut} oncontextmenu={openCopyMenu}>
 <header>
  <div class="heading">
   <span class="spark" aria-hidden="true"><Sparkles size={15} /></span>
   <div class="thread-switch">
    <button type="button" class="thread-btn" bind:this={threadButton} aria-expanded={threadMenuOpen} onclick={() => threadMenuOpen = !threadMenuOpen}>
     <strong>{messages.length ? threadTitle(messages, context, threads.find(item => item.id === conversation)?.customTitle) : t('title')}</strong>
     <ChevronDown size={13} aria-hidden="true" />
    </button>
    {#if threadMenuOpen}
     <div class="thread-popover" bind:this={threadPopover} role="menu" aria-label={t('conversations')}>
      <div class="popover-head-row">
       <span class="popover-head">{t('conversations')}</span>
       <div class="popover-head-actions">
        <button type="button" class="thread-action-btn" title={t('newChat')} disabled={running || sending} onclick={() => void newConversation()}><Plus size={12} aria-hidden="true" /></button>
        {#if threads.length > 0}
         <button type="button" class="thread-action-btn danger" title={t('clearHistory')} disabled={running || sending} onclick={clearAllThreads}><Trash2 size={12} aria-hidden="true" /></button>
        {/if}
       </div>
      </div>
      {#if !threads.length && !messages.length && !context.length}
       <p class="menu-empty">{t('noHistory')}</p>
      {:else}
       {#if !threads.some(item => item.id === conversation) && (messages.length || context.length)}
        <div class="thread-item active">
         <button type="button" class="thread-select" onclick={() => threadMenuOpen = false}>{threadTitle(messages, context)}</button>
        </div>
       {/if}
       {#each threads as item (item.id)}
        <div class="thread-item" class:active={item.id === conversation}>
         {#if editingThreadId === item.id}
          <input class="thread-rename-input" type="text" bind:value={editingThreadTitle}
           onkeydown={e => { if (e.key === 'Enter') { e.preventDefault(); commitRenameThread(item.id); } else if (e.key === 'Escape') { e.stopPropagation(); editingThreadId = null; } }}
           onblur={() => commitRenameThread(item.id)} />
         {:else}
          <button type="button" class="thread-select" disabled={running || sending} onclick={() => switchThread(item.id)}>{item.title}</button>
          <button type="button" class="thread-edit" aria-label={t('renameChat')} title={t('renameChat')} disabled={running || sending} onclick={() => startRenameThread(item)}><Pencil size={11} aria-hidden="true" /></button>
          <button type="button" class="thread-close" aria-label={t('closeChat')} title={t('closeChat')} disabled={running || sending} onclick={() => closeThread(item.id)}><X size={12} aria-hidden="true" /></button>
         {/if}
        </div>
       {/each}
      {/if}
     </div>
    {/if}
   </div>
   <span class="badge" hidden={panelVisible&&troubleshootOpen}>{t(running?'running':'ready')}</span>
  </div>
  <div class="header-actions">
   {#if panelVisible}<button type="button" class="troubleshoot-toggle" aria-pressed={troubleshootOpen} disabled={!troubleshootOpen&&(running||sending)} onclick={()=>troubleshootOpen?troubleshootOpen=false:openTroubleshoot()}>{aiTroubleshootMessages[i18n.resolvedLocale].title}</button>{/if}
   <button type="button" class="icon-btn" title={t('clear')} aria-label={t('clear')} hidden={panelVisible&&troubleshootOpen} onclick={newConversation}><Plus size={15} aria-hidden="true" /></button><button type="button" class="icon-btn" title={t('settings')} aria-label={t('settings')} onclick={onSettings}><Settings size={15} aria-hidden="true" /></button>
  </div>
 </header>
 {#if troubleshootMounted}
  <section class="troubleshoot-view" hidden={!panelVisible||!troubleshootOpen}>
   <div class="troubleshoot-destination">
    <label>{t('provider')}<select value={providerId} disabled={running||sending||!destinationReady} onchange={event=>void selectProvider(event.currentTarget.value)}><option value="">{t('noProvider')}</option>{#each providers as provider (provider.id)}<option value={provider.id}>{provider.name}</option>{/each}</select></label>
    <label>{t('model')}<select value={model} disabled={running||sending||!destinationReady||!providerId} onchange={event=>selectModel(event.currentTarget.value)}><option value="">{t(providerId?'modelUnavailable':'noProvider')}</option>{#each models as choice (choice)}<option value={choice}>{choice}</option>{/each}</select></label>
   </div>
   {#if error&&!destinationReady}<p role="alert" class="error">{error}</p>{/if}
   <AiTroubleshoot {rpc} {...troubleshootDestination()} seed={acceptedSeed} active={panelVisible&&troubleshootOpen} {onAddIncidentEvidence}/>
  </section>
 {/if}
 <div class="legacy-chat" hidden={panelVisible&&troubleshootOpen}>
 <div class="feed" bind:this={feed} onscroll={trackScroll} aria-live="polite" role="log" aria-label={t('message')}>
 {#if !messages.length}<div class="empty"><span class="empty-icon" aria-hidden="true"><Sparkles size={24} /></span><h2>{t('welcome')}</h2><p>{t('welcomeHint')}</p>{#if enabled===false}<button type="button" onclick={onSettings}>{t('disabledHint')}</button>{/if}</div>{/if}
 {#each messages as m,index(index)}<article class:assistant={m.role==='assistant'} class:user={m.role==='user'}><div class="message-role">{m.role==='assistant'?t('title'):t('message')}</div>{#if m.role==='assistant'}{#if m.parts}{#each m.parts as part,partIndex(partIndex)}{#if part.type==='text'}<AiMarkdown text={part.text}/>{:else if part.type==='notice'}<p class="notice" role="status">{readableAiNotice(part,t)}</p>{:else}<AiToolActivity activity={displayActivity(part)} disabled={!running||sending||permissionChanging||approving.includes(part.approval?.approvalId??'')||resolved.includes(part.approval?.approvalId??'')} onApprove={allow=>{if(part.approval)void execute(()=>approve(part.approval!,allow));}}/>{/if}{/each}{:else}<AiMarkdown text={m.content}/>{/if}{:else}<div class="user-text">{m.content}</div>{/if}</article>{/each}
 </div>
 <div class="controls-panels">
 {#if !followLatest&&messages.length}<button type="button" class="jump-latest" onclick={jumpLatest}><span>{t('latest')}</span><ArrowDown size={13} aria-hidden="true" /></button>{/if}
 {#if error}<p role="alert" class="error">{error}</p>{/if}
 {#if permissionChanging}<p role="status">{t('permissionLocked')}</p>{/if}
 {#if (running||sending)&&isNewSeed(troubleshootSeed)}<p role="status">{pendingSeedMessage()}</p>{/if}
 {#if bindingOpen}<section class="binding" aria-label={t('terminalInteraction')}>
 <div class="binding-head">
  <strong>{t('terminalShort')}</strong>
  {#if terminalTarget}<span class="binding-summary">{paneLabel(terminalTarget)}{extraTargets.length?` +${extraTargets.length}`:''}</span>{/if}
  <button type="button" class="binding-close" aria-label={t('cancel')} onclick={()=>bindingOpen=false}><X size={13} aria-hidden="true" /></button>
 </div>
 <label>{t('terminalTarget')}
 <select aria-label={t('terminalTarget')} title={terminalTarget?paneTitle(terminalTarget):t('terminalTarget')} value={terminalTarget?.id??''} disabled={running||sending||permissionChanging} onchange={event=>selectTerminal(event.currentTarget.value)}>
  <option value="">—</option>
  {#if terminalTarget&&!sessions.some(s=>s.id===terminalTarget!.id)}<option value={terminalTarget.id} title={paneTitle(terminalTarget)} disabled>{paneChoiceLabel(terminalTarget)} · {paneText().unavailable}</option>{/if}
  {@render terminalOptions()}
 </select></label>
 <div class="binding-actions"><button disabled={running||sending} onclick={()=>execute(refreshSessions)}>{t('refresh')}</button>
 {#if currentPane()}{@const pane=currentPane()!}<button type="button" title={paneTitle(pane)} disabled={running||sending||permissionChanging||(terminalTarget?.id===pane.id&&sessions.some(s=>s.id===pane.id))} onclick={()=>void execute(selectCurrentPane)}>{paneText().useCurrent}: {paneLabel(pane)}</button>{/if}</div>
 <label><input type="checkbox" checked={readAuthorized} disabled={permissionChanging||(!readAuthorized&&(running||sending))||!terminalTarget||!sessions.some(s=>s.id===terminalTarget!.id)} onchange={event=>authorizeTerminal(event.currentTarget.checked)}/>{t('readShort')}</label>
 {#if readAuthorized&&terminalTarget&&sessions.some(s=>s.id===terminalTarget!.id)&&sessions.length>1}
  <details class="extra-terminals">
   <summary>{t('extraTerminals')} ({extraTargets.length}/{sessions.length-1})</summary>
   <small class="extra-hint">{t('extraTerminalsHint')}</small>
   <div class="extra-list">
    {#each sessions.filter(s=>s.id!==terminalTarget!.id) as session (session.id)}
     <label class="extra-item"><input type="checkbox" checked={extraTargets.some(e=>e.id===session.id)} disabled={running||sending||permissionChanging} onchange={()=>toggleExtraTarget(session)}/><span>{paneLabel(session)}</span></label>
    {/each}
   </div>
  </details>
 {/if}
 <details><summary>{t('terminalInteraction')}</summary>{#if terminalTarget}<p data-terminal-target>{paneTitle(terminalTarget)}</p>{/if}<p>{t('terminalCapabilities')}</p><p>{t('terminalReadScope')}</p><p>{t('terminalToolHelp')}</p></details>
 {#if terminalTarget&&!sessions.some(s=>s.id===terminalTarget!.id)}<p role="status">{t('terminalUnavailable')}</p>{/if}</section>{/if}
 {#if autoConfirm}<section class="auto-confirm" role="alert"><strong data-terminal-target>{terminalTarget?paneLabel(terminalTarget):t('targetChip')} <small>{terminalTarget?.id??''}</small></strong><p>{t('autoWarning')}</p><div class="toolbar"><button onclick={()=>autoConfirm=false}>{t('cancel')}</button><button class="accent" disabled={!terminalTarget||!readAuthorized||running||sending} onclick={confirmAuto}>{t('autoAccept')}</button></div></section>{/if}
 <section data-advanced hidden={!advanced} class="advanced-body" aria-label={t('advanced')}>
 <label>{t('provider')}<select aria-label={t('provider')} value={providerId} disabled={running||sending} onchange={event=>void selectProvider(event.currentTarget.value)}><option value="">{t('noProvider')}</option>{#each providers as provider}<option value={provider.id}>{provider.name}</option>{/each}</select></label>
 <details><summary>{t('context')} ({context.length})</summary>
 <button onclick={()=>execute(refresh)}>{t('refresh')}</button>
 <select aria-label={t('context')} bind:value={kind} onchange={()=>selected=''}><option value="terminal">{t('terminal')}</option><option value="notes">{t('notes')}</option><option value="profile">{t('profile')}</option></select>
 {#if kind==='profile'}
  <HostSelect choices={profileChoices(profiles)} value={selected} label={t('profile')} emptyLabel="—" onChange={id=>selected=id} />
 {:else}
  <select aria-label={t(kind)} bind:value={selected}><option value="">—</option>{#if kind==='terminal'}{@render terminalOptions()}{:else}{#each notes.notes as n (n.id)}<option value={n.id}>{n.title}</option>{/each}{/if}</select>
 {/if}
 {#if kind==='terminal'}<label>{t('lines')}<input type="number" min="1" max="2000" bind:value={lines}/></label>{/if}<button disabled={!selected||running} onclick={()=>execute(attach)}>{t('attach')}</button>
 <p>{t('snapshot')}</p>
 </details>
 <details><summary>{t('clients')}</summary><p>{t('toolsScope')}</p>{#if !clients.length}<p>{t('emptyClients')}</p>{/if}
 {#each clients as entry(entry.config.id)}<section><label><input type="checkbox" value={entry.config.id} bind:group={selectedClients} disabled={!catalogs[entry.config.id]||!entry.trusted||running}/>{entry.config.name}</label><button disabled={!entry.trusted||running} onclick={()=>execute(()=>connect(entry.config.id))}>{t('connect')}</button>
 {#if catalogs[entry.config.id]}<details><summary>{t('discover')}</summary><pre>{JSON.stringify(catalogs[entry.config.id]!.tools,null,2)}</pre></details>{#each catalogs[entry.config.id]!.resources as r}<button onclick={()=>execute(()=>resource(entry.config.id,r.uri))}>{t('resource')}: {r.name}</button>{/each}{#each catalogs[entry.config.id]!.resourceTemplates??[] as template}<section><strong>{template.name}</strong><pre>{template.uriTemplate}</pre><label>{t('templateArgs')}<input bind:value={templateArgs[`${entry.config.id}:${template.uriTemplate}`]} placeholder={'{"path":"value"}'}/></label><button disabled={running} onclick={()=>execute(()=>templateResource(entry.config.id,template.uriTemplate))}>{t('resource')}</button></section>{/each}<label>{t('promptArgs')}<input bind:value={promptArgs}/></label>{#each catalogs[entry.config.id]!.prompts as p}<button onclick={()=>execute(()=>prompt(entry.config.id,p.name))}>{t('prompt')}: {p.name}</button>{/each}{/if}</section>{/each}
 </details>
 <details><summary>{t('preview')} — {contextBytes(context)} {t('bytes')}</summary>{#if readAuthorized&&terminalTarget}<p data-terminal-target>{t('terminalTarget')}: <strong>{paneLabel(terminalTarget)} ({terminalTarget.id})</strong></p><p>{t('terminalBound')}</p>{:else}<p>{t('terminalUnbound')}</p>{/if}<p>{t('history')} ({messages.length})</p>{#if !context.length}<p>{t('noContext')}</p>{/if}{#each context as c,index(index)}<label>{t(c.kind==='resource'?'resource':c.kind==='prompt'?'prompt':c.kind)}: {c.kind==='terminal'?paneLabel({id:c.id,title:c.label}):c.label}<textarea rows="3" bind:value={c.text} disabled={running}></textarea></label><button disabled={running} onclick={()=>context=context.filter((_,i)=>i!==index)}>{t('remove')}</button>{/each}</details>
 <details><summary>{t('privacy')}</summary><p>{t('history')} ({messages.length})</p></details>
 </section>
 </div>
 <div class="composer-wrap">
 {#if contextMenuOpen}
  <div class="context-popover" bind:this={contextPopover} role="dialog" aria-label={t('contextMenu')}>
   {#if contextMenuOpen==='root'}
    <div class="popover-head">{t('contextMenu')}</div>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('terminal')}><TerminalIcon size={14} aria-hidden="true" /><span>{t('mentionTerminal')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('notes')}><BookOpen size={14} aria-hidden="true" /><span>{t('mentionNote')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('hosts')}><Server size={14} aria-hidden="true" /><span>{t('mentionHost')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('scripts')}><FileCode2 size={14} aria-hidden="true" /><span>{t('mentionScript')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('proxies')}><Globe size={14} aria-hidden="true" /><span>{t('mentionProxy')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('forwarding')}><ArrowLeftRight size={14} aria-hidden="true" /><span>{t('mentionForwarding')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <button type="button" class="menu-item" onclick={()=>openContextMenu('slash')}><Slash size={14} aria-hidden="true" /><span>{t('slashCommands')}</span><ChevronRight size={13} class="menu-chevron" aria-hidden="true" /></button>
    <div class="menu-sep"></div>
    <button type="button" class="menu-item" onclick={()=>{closeContextMenu();advanced=!advanced;}}><SlidersHorizontal size={14} aria-hidden="true" /><span>{t('moreOptions')}</span></button>
   {:else}
    <div class="popover-subhead">
     <button type="button" class="sub-back" onclick={()=>{mentionTrigger=null;openContextMenu('root');}}>←</button>
     <span>{contextMenuOpen==='notes'?t('mentionNote'):contextMenuOpen==='hosts'?t('mentionHost'):contextMenuOpen==='terminal'?t('mentionTerminal'):contextMenuOpen==='scripts'?t('mentionScript'):contextMenuOpen==='proxies'?t('mentionProxy'):contextMenuOpen==='forwarding'?t('mentionForwarding'):t('slashCommands')}</span>
    </div>
    {#if contextMenuOpen!=='slash'}
     <div class="sub-tabs" role="tablist">
      <button type="button" role="tab" aria-selected={contextMenuOpen==='notes'} class:active={contextMenuOpen==='notes'} onclick={()=>{contextMenuOpen='notes';activeMenuIndex=0;}}>{t('notes')}</button>
      <button type="button" role="tab" aria-selected={contextMenuOpen==='terminal'} class:active={contextMenuOpen==='terminal'} onclick={()=>{contextMenuOpen='terminal';activeMenuIndex=0;}}>{t('terminal')}</button>
      <button type="button" role="tab" aria-selected={contextMenuOpen==='hosts'} class:active={contextMenuOpen==='hosts'} onclick={()=>{contextMenuOpen='hosts';activeMenuIndex=0;}}>{t('profile')}</button>
      <button type="button" role="tab" aria-selected={contextMenuOpen==='scripts'} class:active={contextMenuOpen==='scripts'} onclick={()=>{contextMenuOpen='scripts';activeMenuIndex=0;}}>{t('script')}</button>
      <button type="button" role="tab" aria-selected={contextMenuOpen==='proxies'} class:active={contextMenuOpen==='proxies'} onclick={()=>{contextMenuOpen='proxies';activeMenuIndex=0;}}>{t('proxy')}</button>
      <button type="button" role="tab" aria-selected={contextMenuOpen==='forwarding'} class:active={contextMenuOpen==='forwarding'} onclick={()=>{contextMenuOpen='forwarding';activeMenuIndex=0;}}>{t('forwarding')}</button>
     </div>
     <input class="menu-search" type="search" placeholder={contextMenuOpen==='notes'?t('searchNotes'):contextMenuOpen==='hosts'?t('searchHosts'):contextMenuOpen==='terminal'?t('searchTerminals'):contextMenuOpen==='scripts'?t('searchScripts'):contextMenuOpen==='proxies'?t('searchProxies'):t('searchForwarding')} bind:value={mentionQuery} oninput={()=>{activeMenuIndex=0;}} onkeydown={event=>void handleMenuKeydown(event,true)}/>
    {/if}
    <div class="menu-list" bind:this={menuListEl} role="listbox" aria-label={t('contextMenu')}>
     {#if contextMenuOpen==='notes'}
      {#each filteredNotes() as note, i (note.id)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void attachNoteItem(note)}><BookOpen size={13} aria-hidden="true" /><span class="menu-label">{note.title}</span></button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='hosts'}
      {#each filteredHosts() as choice, i (choice.id)}
       {@const profile=profiles.find(p=>p.id===choice.id)}
       {#if profile}
        <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void attachHostItem(profile)}><Server size={13} aria-hidden="true" /><span class="menu-label">{choice.label}</span><small class="menu-detail">{choice.detail}</small></button>
       {/if}
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='terminal'}
      {#each filteredTerminals() as session, i (session.id)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void execute(()=>attachTerminalItem(session))}><TerminalIcon size={13} aria-hidden="true" /><span class="menu-label">{paneLabel(session)}</span></button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='scripts'}
      {#each filteredScripts() as script, i (script.id)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void attachScriptItem(script)}><FileCode2 size={13} aria-hidden="true" /><span class="menu-label">{script.name}</span>{#if script.description}<small class="menu-detail">{script.description}</small>{/if}</button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='proxies'}
      {#each filteredProxies() as proxy, i (proxy.id)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void attachProxyItem(proxy)}><Globe size={13} aria-hidden="true" /><span class="menu-label">{proxy.name}</span><small class="menu-detail">{proxy.config.kind}</small></button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='forwarding'}
      {#each filteredForwarding() as rule, i (rule.id)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>void attachForwardingItem(rule)}><ArrowLeftRight size={13} aria-hidden="true" /><span class="menu-label">{rule.name}</span><small class="menu-detail">{rule.kind} :{rule.bind_port}</small></button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {:else if contextMenuOpen==='slash'}
      {#each activeSlashItems() as cmd, i (cmd)}
       <button type="button" role="option" aria-selected={activeMenuIndex===i} data-menu-active={activeMenuIndex===i} class="menu-item" class:active={activeMenuIndex===i} onmouseenter={()=>{activeMenuIndex=i;}} onclick={()=>runSlashCommand(cmd)}>
        {#if cmd==='clear'}<Plus size={13} aria-hidden="true" /><span>/clear</span><small class="menu-detail">{t('cmdClear')}</small>
        {:else if cmd==='troubleshoot'}<Sparkles size={13} aria-hidden="true" /><span>/troubleshoot</span><small class="menu-detail">{t('cmdTroubleshoot')}</small>
        {:else}<TerminalIcon size={13} aria-hidden="true" /><span>/bind</span><small class="menu-detail">{t('cmdBind')}</small>{/if}
       </button>
      {:else}<p class="menu-empty">{t('noMatches')}</p>{/each}
     {/if}
    </div>
   {/if}
  </div>
 {/if}
 <div class="composer">
  <div class="composer-resize" role="separator" aria-orientation="horizontal" aria-label="Resize input" onpointerdown={startComposerResize}><span></span></div>
  {#if context.length}
   <div class="context-chips" aria-label={t('context')}>
    {#each context as c,index(index)}
     <span class="ctx-chip" title={c.label}>
      {#if c.kind==='notes'}<BookOpen size={11} aria-hidden="true" />{:else if c.kind==='profile'}<Server size={11} aria-hidden="true" />{:else if c.kind==='script'}<FileCode2 size={11} aria-hidden="true" />{:else if c.kind==='proxy'}<Globe size={11} aria-hidden="true" />{:else if c.kind==='forwarding'}<ArrowLeftRight size={11} aria-hidden="true" />{:else}<TerminalIcon size={11} aria-hidden="true" />{/if}
      <span class="ctx-label">{c.kind==='terminal'?paneLabel({id:c.id,title:c.label}):c.label}</span>
      <button type="button" class="ctx-remove" aria-label={t('remove')} disabled={running} onclick={()=>context=context.filter((_,i)=>i!==index)}><X size={11} aria-hidden="true" /></button>
     </span>
    {/each}
   </div>
  {/if}
  <textarea bind:this={composerEl} aria-label={t('message')} placeholder={t('placeholder')} rows="3" style:height={`${composerHeight}px`} bind:value={message} oninput={onComposerInput} disabled={running||sending||enabled===false} onkeydown={onComposerKeydown}></textarea>
  <div class="composer-options"><div class="model-select"><select aria-label={t('model')} title={providers.find(p=>p.id===providerId)?.name??t('noProvider')} value={model} onchange={event=>selectModel(event.currentTarget.value)} disabled={running||sending||!providerId}><option value="">{t(providerId?'modelUnavailable':'noProvider')}</option>{#each models as choice}<option value={choice}>{providers.find(p=>p.id===providerId)?.name} · {choice}</option>{/each}</select></div></div>
  <div class="composer-bottom"><div class="composer-tools"><button type="button" bind:this={plusButton} class:active={!!contextMenuOpen||advanced} aria-label={t('addContext')} title={t('addContext')} onclick={()=>openContextMenu('root')}><Plus size={14} aria-hidden="true" />{#if context.length}<small>{context.length}</small>{/if}</button><button type="button" class="terminal-chip" class:active={readAuthorized} title={terminalTarget?paneTitle(terminalTarget):t('terminalTarget')} onclick={openBinding}><TerminalIcon size={12} aria-hidden="true" /><span>{readAuthorized?(extraTargets.length?`${t('linked')} (${1+extraTargets.length})`:t('linked')):t('targetChip')}</span></button></div><select class="mode" aria-label={t('mode')} value={mode} disabled={permissionChanging||sending} onchange={event=>void changeMode(event.currentTarget.value as AiPermissionMode)}><option value="observer">{t('observer')}</option><option value="confirm">{t('confirm')}</option><option value="auto">{t('auto')}</option></select>{#if running||sending}<button type="button" class="send stop" aria-label={t('stop')} title={t('stop')} onclick={()=>execute(stop)}><Square size={12} aria-hidden="true" /></button>{:else}<button type="button" class="send" aria-label={t('sendShort')} title={t('sendShort')} disabled={sending||!message.trim()||enabled===false} onclick={()=>execute(send)}><ArrowUp size={15} aria-hidden="true" /></button>{/if}</div>
 </div>
 <div class="footer-status" role="status">{status||t(mode==='observer'?'observer':readAuthorized?'terminalShort':'noContext')}</div>
 </div>
 </div>
 {#if copyMenu && panelVisible}
  <button class="selection-copy" data-ai-selection-copy="" bind:this={copyButton}
   style:left={`${copyMenu.x}px`} style:top={`${copyMenu.y}px`}
   onclick={() => { if (copyMenu) copySelection(copyMenu.text); copyMenu = null; }}>{i18n.t('common.copy')}</button>
 {/if}
</div>
<style>
  .chat {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    min-width: 0;
    box-sizing: border-box;
    color: var(--color-fg);
    background: var(--color-panel);
    font-size: var(--text-compact);
    overflow: hidden;
  }

  .chat:focus:not(:focus-visible) {
    outline: none;
  }

  .selection-copy {
    position: fixed;
    z-index: var(--z-menu);
    padding: 5px 14px;
    background: var(--color-surface-raised);
    box-shadow: var(--shadow-panel);
  }

  .selection-copy:hover {
    background: var(--color-accent-soft);
  }

  .legacy-chat {
    display: flex;
    flex-direction: column;
    flex: 1;
    min-height: 0;
    min-width: 0;
  }

  .troubleshoot-view {
    flex: 1;
    min-height: 0;
    min-width: 0;
    overflow: auto;
  }

  .chat [hidden] {
    display: none;
  }

  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    background: var(--color-bg-soft);
    border-bottom: 1px solid var(--color-border-soft);
    flex: none;
    gap: 8px;
  }

  .heading,
  .header-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }

  .spark {
    display: inline-grid;
    place-items: center;
    color: var(--color-accent);
  }

  .heading strong {
    font-size: var(--text-compact);
    font-weight: 600;
  }

  .badge {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    background: var(--color-panel-2);
    border: 1px solid var(--color-border-soft);
    border-radius: 999px;
    padding: 0 7px;
    line-height: 1.5;
  }

  .header-actions .icon-btn {
    display: inline-grid;
    place-items: center;
    width: 26px;
    height: 26px;
    border: 0;
    padding: 0;
    border-radius: var(--radius-xs);
    background: transparent;
    color: var(--color-fg-muted);
  }

  .header-actions .icon-btn:hover:not(:disabled) {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .header-actions .troubleshoot-toggle {
    font-size: var(--text-meta);
    white-space: nowrap;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-xs);
    padding: 3px 8px;
    background: var(--color-panel-2);
  }

  .troubleshoot-toggle[aria-pressed='true'] {
    color: var(--color-accent-text);
    background: var(--color-accent-soft);
    border-color: color-mix(in oklab, var(--color-accent) 45%, var(--color-border-soft));
  }

  .troubleshoot-destination {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
    padding: 6px 12px 0;
  }

  .troubleshoot-view > .error {
    padding: 0 12px;
  }

  .binding-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .notice {
    font-size: var(--text-compact);
    color: var(--color-fg);
    padding: 8px 10px;
    background: var(--color-bg-soft);
    border-left: 2px solid var(--color-accent);
    border-radius: var(--radius-xs);
  }

  .jump-latest {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    margin: 0 auto 8px;
    padding: 4px 10px;
    border-radius: 999px;
    font-size: var(--text-meta);
  }

  .advanced-body[hidden] {
    display: none;
  }

  .feed {
    flex: 1 1 60px;
    overflow: auto;
    min-height: 60px;
    min-width: 0;
    padding: 12px 10px;
    scrollbar-gutter: stable;
  }

  .empty {
    display: flex;
    min-height: 200px;
    height: 100%;
    box-sizing: border-box;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    padding: 20px 10px;
    gap: 8px;
  }

  .empty-icon {
    display: inline-grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border-radius: var(--radius-md);
    background: var(--color-accent-soft);
    color: var(--color-accent);
  }

  .empty h2 {
    font-size: var(--text-section);
    font-weight: 600;
    margin: 4px 0 0;
  }

  .empty p {
    font-size: var(--text-compact);
    color: var(--color-fg-muted);
    max-width: 340px;
    line-height: 1.55;
    margin: 0;
  }

  p {
    font-size: var(--text-compact);
    color: var(--color-fg);
    margin: 6px 0;
    line-height: 1.55;
  }

  article {
    margin: 0 0 18px;
    min-width: 0;
  }

  .message-role {
    font-size: var(--text-meta);
    font-weight: 600;
    color: var(--color-fg-muted);
    margin-bottom: 5px;
  }

  .user {
    margin-left: 8px;
  }

  .user-text {
    font-size: var(--text-compact);
    padding: 8px 10px;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-md) var(--radius-md) 2px var(--radius-md);
    background: var(--color-bg-soft);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    line-height: 1.55;
    user-select: text;
  }

  .assistant .message-role {
    color: var(--color-accent-text);
  }

  .controls-panels {
    flex: 0 1 auto;
    padding: 0 8px;
    min-width: 0;
    min-height: 0;
    max-height: 45%;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
  }

  .composer-wrap {
    position: relative;
    flex: none;
    padding: 4px 8px 6px;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .composer {
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-md);
    background: var(--color-bg);
    overflow: hidden;
    box-shadow: var(--shadow-sm);
    transition: border-color var(--duration-fast) ease, box-shadow var(--duration-fast) ease;
  }

  .composer:focus-within {
    border-color: var(--color-accent);
    box-shadow: 0 0 0 2px color-mix(in oklab, var(--color-accent) 18%, transparent);
  }

  button,
  input,
  select,
  textarea {
    font: inherit;
    color: var(--color-fg);
    background: var(--color-bg-soft);
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-xs);
    padding: 5px 8px;
    max-width: 100%;
    min-width: 0;
    box-sizing: border-box;
    transition: background-color var(--duration-fast) ease, border-color var(--duration-fast) ease, color var(--duration-fast) ease;
  }

  button {
    cursor: pointer;
  }

  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }

  button:focus-visible,
  select:focus-visible,
  input:focus-visible,
  textarea:focus-visible,
  summary:focus-visible {
    outline: 2px solid var(--color-focus-ring);
    outline-offset: 2px;
  }

  .composer-resize {
    height: 7px;
    display: grid;
    place-items: center;
    cursor: ns-resize;
    touch-action: none;
  }

  .composer-resize span {
    width: 28px;
    height: 2px;
    border-radius: 999px;
    background: var(--color-border);
    opacity: 0.45;
    transition: opacity var(--duration-fast) ease, background-color var(--duration-fast) ease;
  }

  .composer-resize:hover span {
    opacity: 1;
    background: var(--color-accent);
  }

  .composer textarea {
    font-size: var(--text-compact);
    border: 0;
    border-radius: 0;
    resize: none;
    display: block;
    width: 100%;
    min-height: 48px;
    max-height: 360px;
    line-height: 1.5;
    padding: 4px 12px 8px;
    background: transparent;
    outline: none;
  }

  .composer-options {
    padding: 0 8px 4px;
  }

  .model-select {
    display: flex;
    gap: 4px;
  }

  .model-select select {
    border: 0;
    background: transparent;
    color: var(--color-fg-muted);
    font-size: var(--text-meta);
    max-width: 100%;
    padding: 2px 4px;
  }

  .composer-bottom {
    display: flex;
    gap: 5px;
    align-items: center;
    padding: 4px 8px 6px;
    border-top: 1px solid color-mix(in oklab, var(--color-border-soft) 60%, transparent);
  }

  .composer-tools {
    display: flex;
    align-items: center;
    gap: 4px;
    min-width: 0;
    flex: 1;
  }

  .composer-tools button {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 1px solid transparent;
    background: transparent;
    padding: 4px 6px;
    min-height: 26px;
    border-radius: var(--radius-xs);
    color: var(--color-fg-muted);
  }

  .composer-tools button:hover:not(:disabled) {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .composer-tools .terminal-chip {
    font-size: var(--text-meta);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 132px;
  }

  .composer-tools .active {
    color: var(--color-accent-text);
    background: var(--color-accent-soft);
    border-color: color-mix(in oklab, var(--color-accent) 35%, var(--color-border-soft));
  }

  .mode {
    font-size: var(--text-meta);
    padding: 3px 4px;
    border: 0;
    background: transparent;
    color: var(--color-fg-muted);
    width: 78px;
  }

  .send {
    display: inline-grid;
    place-items: center;
    background: var(--color-accent);
    color: var(--color-accent-fg);
    border: 0;
    border-radius: var(--radius-sm);
    width: 28px;
    height: 28px;
    padding: 0;
    flex: none;
  }

  .send:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  .stop {
    background: var(--color-danger-soft);
    color: var(--color-danger);
    border: 1px solid color-mix(in oklab, var(--color-danger) 50%, var(--color-border-soft));
  }

  .footer-status {
    font-size: var(--text-meta);
    text-align: center;
    color: var(--color-fg-muted);
    min-height: 16px;
    padding-top: 4px;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .binding,
  .auto-confirm {
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-md);
    background: var(--color-bg-soft);
    padding: 10px;
    margin-bottom: 8px;
  }

  .auto-confirm {
    border-color: color-mix(in oklab, var(--color-danger) 55%, var(--color-border-soft));
    background: var(--color-danger-soft);
    font-size: var(--text-meta);
  }

  .auto-confirm small {
    display: block;
    color: var(--color-fg-muted);
    overflow-wrap: anywhere;
  }

  .toolbar {
    display: flex;
    gap: 6px;
    justify-content: flex-end;
    flex-wrap: wrap;
  }

  .accent {
    color: var(--color-accent-text);
    border-color: var(--color-accent);
  }

  label {
    display: block;
    margin: 6px 0;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
  }

  label select,
  label textarea {
    display: block;
    width: 100%;
    margin-top: 4px;
    color: var(--color-fg);
  }

  .binding label:has(input) {
    display: flex;
    align-items: center;
    gap: 6px;
    color: var(--color-fg);
  }

  details {
    margin: 5px 0;
  }

  summary {
    cursor: pointer;
    color: var(--color-fg-muted);
    font-size: var(--text-meta);
    padding: 4px 0;
  }

  .advanced-body {
    max-height: 230px;
    overflow: auto;
    border: 1px solid var(--color-border-soft);
    border-radius: var(--radius-sm);
    background: var(--color-bg-soft);
    padding: 8px;
    margin-bottom: 6px;
  }

  .advanced-body select,
  .advanced-body input {
    margin: 3px 0;
  }

  .advanced-body textarea {
    width: 100%;
    resize: vertical;
  }

  pre {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    max-height: 200px;
    overflow: auto;
    font: var(--text-meta)/1.5 var(--font-mono);
    user-select: text;
  }

  .error {
    color: var(--color-danger);
    overflow-wrap: anywhere;
  }

  input[type=number] {
    width: 78px;
  }

  @media (max-width: 340px) {
    header {
      padding: 8px;
    }
    .badge {
      display: none;
    }
    .feed {
      padding: 12px 9px;
    }
    .controls-panels,
    .composer-wrap {
      padding-left: 7px;
      padding-right: 7px;
    }
    .composer-tools .terminal-chip {
      max-width: 100px;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    * {
      scroll-behavior: auto !important;
      transition: none !important;
      animation: none !important;
    }
  }

  .thread-switch {
    position: relative;
    min-width: 0;
  }

  .thread-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    border: 0;
    background: transparent;
    padding: 2px 6px;
    border-radius: var(--radius-xs);
    max-width: 220px;
  }

  .thread-btn strong {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .thread-btn:hover {
    background: var(--color-surface-hover);
  }

  .thread-popover {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    width: 250px;
    max-height: 280px;
    overflow: auto;
    z-index: var(--z-menu);
    background: var(--color-surface-raised);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-panel);
    padding: 4px;
  }

  .popover-head-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 4px;
  }

  .popover-head {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    padding: 2px 4px;
    font-weight: 600;
  }

  .popover-head-actions {
    display: flex;
    align-items: center;
    gap: 2px;
  }

  .thread-action-btn {
    border: 0;
    background: transparent;
    padding: 3px;
    border-radius: var(--radius-xs);
    color: var(--color-fg-muted);
    display: inline-grid;
    place-items: center;
  }

  .thread-action-btn:hover:not(:disabled) {
    background: var(--color-surface-hover);
    color: var(--color-fg);
  }

  .thread-action-btn.danger:hover:not(:disabled) {
    color: var(--color-danger);
  }

  .thread-rename-input {
    flex: 1;
    min-width: 0;
    padding: 3px 6px;
    font-size: var(--text-compact);
  }

  .thread-edit {
    flex: none;
    border: 0;
    background: transparent;
    padding: 4px;
    color: var(--color-fg-muted);
    opacity: 0.7;
  }

  .thread-edit:hover:not(:disabled) {
    opacity: 1;
    color: var(--color-fg);
  }

  .thread-item {
    display: flex;
    align-items: center;
    gap: 2px;
    border-radius: var(--radius-xs);
  }

  .thread-item.active {
    background: var(--color-accent-soft);
  }

  .thread-select {
    flex: 1;
    min-width: 0;
    text-align: left;
    border: 0;
    background: transparent;
    padding: 5px 8px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--text-compact);
  }

  .thread-close {
    flex: none;
    border: 0;
    background: transparent;
    padding: 4px;
    color: var(--color-fg-muted);
  }

  .thread-close:hover:not(:disabled) {
    color: var(--color-danger);
  }

  .binding-head {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: 4px;
  }

  .binding-summary {
    font-size: var(--text-meta);
    color: var(--color-accent-text);
    background: var(--color-accent-soft);
    border-radius: var(--radius-xs);
    padding: 1px 6px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 200px;
  }

  .binding-close {
    margin-left: auto;
    border: 0;
    background: transparent;
    padding: 2px;
    color: var(--color-fg-muted);
    display: inline-grid;
    place-items: center;
  }

  .binding-close:hover {
    color: var(--color-fg);
  }

  .extra-terminals {
    margin-top: 6px;
    padding-top: 6px;
    border-top: 1px solid var(--color-border-soft);
  }

  .extra-hint {
    display: block;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    margin-bottom: 4px;
  }

  .extra-list {
    display: flex;
    flex-direction: column;
    gap: 3px;
    max-height: 110px;
    overflow: auto;
  }

  .extra-item {
    display: flex;
    align-items: center;
    gap: 6px;
    margin: 0;
    color: var(--color-fg);
    cursor: pointer;
  }

  .context-popover {
    position: absolute;
    bottom: calc(100% - 2px);
    left: 8px;
    right: 8px;
    max-width: 340px;
    z-index: var(--z-menu);
    background: var(--color-surface-raised);
    border: 1px solid var(--color-border);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-panel);
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .popover-subhead {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: var(--text-meta);
    font-weight: 600;
    padding-bottom: 2px;
  }

  .sub-back {
    border: 0;
    background: transparent;
    padding: 2px 6px;
    color: var(--color-fg-muted);
  }

  .sub-tabs {
    display: flex;
    gap: 2px;
    overflow-x: auto;
    padding-bottom: 2px;
    scrollbar-width: thin;
  }

  .sub-tabs button {
    border: 0;
    background: transparent;
    padding: 2px 6px;
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    border-radius: var(--radius-xs);
    white-space: nowrap;
    flex-shrink: 0;
  }

  .sub-tabs button.active {
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
  }

  .menu-search {
    width: 100%;
    font-size: var(--text-compact);
    padding: 5px 8px;
  }

  .menu-list {
    max-height: 200px;
    overflow: auto;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .menu-item {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    text-align: left;
    border: 0;
    background: transparent;
    padding: 6px 8px;
    border-radius: var(--radius-xs);
    font-size: var(--text-compact);
    color: var(--color-fg);
  }

  .menu-item.active {
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
  }

  .menu-item:hover {
    background: var(--color-surface-hover);
  }

  .menu-label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .menu-detail {
    color: var(--color-fg-muted);
    font-size: var(--text-meta);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    max-width: 140px;
  }

  :global(.menu-chevron) {
    margin-left: auto;
    color: var(--color-fg-muted);
    flex: none;
  }

  .menu-sep {
    height: 1px;
    background: var(--color-border-soft);
    margin: 2px 4px;
  }

  .menu-empty {
    font-size: var(--text-meta);
    color: var(--color-fg-muted);
    padding: 8px;
    margin: 0;
    text-align: center;
  }

  .context-chips {
    display: flex;
    flex-wrap: wrap;
    gap: 4px;
    padding: 6px 8px 0;
  }

  .ctx-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    max-width: 180px;
    padding: 2px 6px;
    border-radius: var(--radius-xs);
    background: var(--color-accent-soft);
    color: var(--color-accent-text);
    border: 1px solid color-mix(in oklab, var(--color-accent) 30%, var(--color-border-soft));
    font-size: var(--text-meta);
  }

  .ctx-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .ctx-remove {
    border: 0;
    background: transparent;
    padding: 0 2px;
    display: inline-grid;
    place-items: center;
    color: inherit;
    opacity: 0.75;
  }

  .ctx-remove:hover:not(:disabled) {
    opacity: 1;
  }
</style>
