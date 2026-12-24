const { test } = require('node:test')
const assert = require('node:assert/strict')
const { JSDOM } = require('jsdom')
const fs = require('node:fs')
const path = require('node:path')
const { inspectPage, allowed, fingerprint } = require('../extension/page.mjs')
const page = 'https://example.test/feedback'
function fixture() {
  const { window } = new JSDOM(fs.readFileSync(path.join(__dirname,'form.html'),'utf8'), {
    url: page, runScripts:'outside-only'
  })
  // jsdom does not do layout. Supply visibility only for the test document.
  window.HTMLElement.prototype.getClientRects = function () { return this.hidden ? [] : [{}] }
  const doc = window.document
  doc.body.innerText = doc.body.textContent
  const box = doc.querySelector('textarea')
  box.focus()
  const call = window.eval('(' + inspectPage.toString() + ')')
  return { doc, box, run: (cmd,data,url=page) => call(cmd,url,data) }
}
const locale=lang=>require(`../extension/_locales/${lang}/messages.json`)
const speak=lang=>(id,values=[])=>{
  const entry=locale(lang)[id]
  assert.ok(entry,'нет строки '+id)
  return entry.message.replace(/\$(\d)/g,(_,n)=>values[n-1]??'')
}
test('minimal permissions, no site list or automatic scripts',()=>{
  const m=require('../extension/manifest.json')
  assert.deepEqual(m.permissions,['activeTab','scripting','storage'])
  assert.equal(m.incognito,'not_allowed')
  for(const key of ['host_permissions','optional_permissions','optional_host_permissions','content_scripts','externally_connectable','web_accessible_resources'])
    assert.ok(!(key in m),key)
  const dir=path.join(__dirname,'../extension')
  for(const f of ['popup.mjs','mark.mjs','page.mjs','cleanup.js','popup.css','popup.html'])
    assert.doesNotMatch(fs.readFileSync(path.join(dir,f),'utf8'),/https?:\/\/|fetch\(|XMLHttp|sendBeacon|WebSocket|storage\.(?:local|sync)|\.submit\(/,f)
})
test('both languages say the same things and every string is used',()=>{
  const [ru,en]=['ru','en'].map(locale)
  assert.deepEqual(Object.keys(ru),Object.keys(en))
  const dir=path.join(__dirname,'../extension')
  const code=['popup.mjs','popup.html','manifest.json'].map(f=>fs.readFileSync(path.join(dir,f),'utf8')).join('\n')
  for(const id of Object.keys(ru)){
    const holes=t=>(t.message.match(/\$\d/g)||[]).sort()
    assert.deepEqual(holes(ru[id]),holes(en[id]),id)
    assert.match(code,new RegExp(`['"]${id}['"]|__MSG_${id}__`),id)
    assert.doesNotMatch(en[id].message,/[а-яё]/i,id)
  }
  for(const [,id] of code.matchAll(/data-text="(\w+)"/g))assert.ok(ru[id],id)
})
test('typefaces are the ones of the application',()=>{
  for(const f of ['Unbounded-SemiBold.ttf','GolosText-Regular.ttf','GolosText-Bold.ttf','OFL-Unbounded.txt','OFL-GolosText.txt'])
    assert.ok(fs.readFileSync(path.join(__dirname,'../extension/fonts',f)).equals(fs.readFileSync(path.join(__dirname,'../../ui/fonts',f))),f)
})
test('the mark rests, breathes and answers a click',async()=>{
  const {brackets}=await import('../extension/mark.mjs')
  const still=brackets()
  assert.equal(still.match(/M/g).length,14)
  assert.doesNotMatch(still,/NaN|undefined/)
  assert.notEqual(brackets({time:1}),still)
  assert.notEqual(brackets({time:1,burst:1}),brackets({time:1}))
})
test('page and path isolation',async()=>{
  assert.ok(allowed(page) && allowed('http://127.0.0.1:8080'))
  for(const url of ['http://example.org','file:///tmp/a','chrome://settings','https://user:pass@example.org'])assert.ok(!allowed(url))
  assert.notEqual(await fingerprint(page),await fingerprint(page+'?other'))
})
test('restore after reload emits one input and never submits',()=>{
  const first=fixture()
  first.box.value='Привет\nHello'
  const saved=first.run('save')
  const {doc,box,run}=fixture()
  let edits=0, submits=0
  doc.addEventListener('input',()=>edits++)
  doc.addEventListener('submit',()=>submits++)
  assert.ok(run('restore',saved).restored)
  assert.equal(box.value,first.box.value)
  assert.equal(edits,1)
  assert.equal(submits,0)
  assert.equal(run('restore',saved).error,'occupied')
})
test('changed page, target, duplicate, hidden and short fields',()=>{
  const {doc,box,run}=fixture()
  box.value='hello'
  const saved=run('save')
  box.value=''
  assert.equal(run('restore',saved,page+'/other').error,'changed')
  box.maxLength=2
  assert.equal(run('restore',saved).error,'length')
  box.id='else'
  assert.equal(run('restore',saved).error,'changed')
  box.id='comment'
  box.hidden=true
  assert.equal(run('save').error,'field')
  box.hidden=false
  doc.querySelector('label:nth-child(2)').append(box.cloneNode())
  assert.equal(run('restore',saved).error,'field')
  assert.equal(box.value,'')
})
test('private data and login forms excluded',()=>{
  const {box,doc,run}=fixture()
  for(const value of ['OTP 123456','123456','password=sample','Bearer fake','1111 1111 1111 1111',
    'Мой пароль: лето','password is summer','Код из СМС 4821','cvv 123','-----BEGIN PRIVATE KEY-----',
    'https://user:pass@example.org/a','ghp_abcdefghijklmnop1234','sk-abcdefghijklmnop','eyJhbGciOiJI.eyJzdWIiOiIx']){
    box.value=value
    assert.equal(run('save').error,'private')
  }
  box.value='hello'
  doc.querySelector('input').type='password'
  assert.equal(run('save').error,'private')
  doc.querySelector('input').focus()
  assert.equal(run('save').error,'field')
})
test('missing required field and renewal warning, no change to consent',()=>{
  const {doc,run}=fixture()
  const r=run('check')
  assert.equal(r.missing,1)
  assert.ok(r.recurring)
  assert.equal(r.checked,1)
  assert.ok(run('focus').focused)
  assert.equal(doc.activeElement.name,'subject')
  assert.ok(doc.querySelector('[type=checkbox]').checked)
  doc.activeElement.value='hello'
  assert.equal(run('check').missing,0)
})
test('ordinary text is not taken for a secret',()=>{
  const {box,run}=fixture()
  for(const value of ['Ошибка 404 при оплате доставки','Shipping took 2000 years','Заказ от 12.12.2026, 2 штуки','Подключение не работает']){
    box.value=value
    assert.equal(run('save').text,value)
  }
  box.value=' \n '
  assert.equal(run('save').error,'length')
  box.value='я'.repeat(12001)
  assert.equal(run('save').error,'length')
})
test('fields that ask for secrets, whatever part of the page says so',()=>{
  const marks=[
    b=>b.setAttribute('autocomplete','one-time-code'),
    b=>b.setAttribute('autocomplete','off'),
    b=>b.setAttribute('placeholder','API token'),
    b=>b.setAttribute('aria-label','Секретная фраза'),
    b=>b.closest('label').insertAdjacentHTML('afterbegin','<span>Приватный <b>ключ</b></span>'),
    b=>b.form.setAttribute('autocomplete','off'),
    b=>b.form.insertAdjacentHTML('beforeend','<input autocomplete="billing cc-number">'),
    b=>b.form.insertAdjacentHTML('beforeend','<input name="cvc">'),
    b=>b.form.insertAdjacentHTML('beforeend','<label>Номер карты <input name="n"></label>'),
    b=>b.form.insertAdjacentHTML('beforeend','<input type="password">')
  ]
  for(const mark of marks){
    const {box,run}=fixture()
    box.value='hello'
    assert.ok(run('save').text)
    mark(box)
    assert.equal(run('save').error,'private',String(mark))
  }
  // A service token of the site is in nearly every form and asks nobody for anything.
  const {box,run}=fixture()
  box.form.insertAdjacentHTML('beforeend','<input type="hidden" name="csrf_token" value="x"><input name="id">')
  box.closest('label').insertAdjacentHTML('afterbegin','<span>Заключение, ключевые выводы</span>')
  box.value='hello'
  const saved=run('save')
  assert.equal(saved.text,'hello')
  box.value=''
  assert.ok(run('restore',saved).restored)
})
test('hidden, locked and unnamed fields are left alone',()=>{
  const changes=[b=>b.readOnly=true,b=>b.disabled=true,b=>b.style.opacity='0',b=>b.style.visibility='hidden',
    b=>b.setAttribute('aria-hidden','true'),b=>b.parentElement.setAttribute('inert',''),b=>{b.id='';b.name=''}]
  for(const change of changes){
    const {box,run}=fixture()
    box.value='hello'
    change(box)
    assert.equal(run('save').error,'field',String(change))
  }
})
test('a radio group is one question, a styled box still counts, free is not paid',()=>{
  const {doc,run}=fixture()
  const form=doc.querySelector('form')
  form.insertAdjacentHTML('beforeend',`<input type=radio required name=plan value=a><input type=radio required name=plan value=b>
    <input type=checkbox required name=terms style="opacity:0"><input required name=ghost hidden>
    <label><input type=checkbox checked> Бесплатная доставка</label>`)
  const r=run('check')
  assert.equal(r.missing,3)
  assert.equal(r.first,'Тема')
  assert.equal(r.checked,1)
  form.querySelector('[value=b]').checked=true
  assert.equal(run('check').missing,2)
})
test('check reads no typed values',()=>{
  const {doc,run}=fixture()
  for(const e of doc.querySelectorAll('input,textarea'))
    Object.defineProperty(e,'value',{get(){assert.fail('прочитано значение поля')}})
  run('check')
  run('focus')
})
test('draft leaves with its tab and follows a swapped one',async()=>{
  const state={'draft-1':{text:'a'},'draft-2':{text:'b'}}
  const on={}
  const chrome={storage:{session:{
    get:async k=>({[k]:state[k]}),set:async o=>{Object.assign(state,o)},remove:async k=>{delete state[k]}
  }},tabs:{onRemoved:{addListener:f=>on.removed=f},onReplaced:{addListener:f=>on.replaced=f}}}
  new Function('chrome',fs.readFileSync(path.join(__dirname,'../extension/cleanup.js'),'utf8'))(chrome)
  await on.removed(1)
  assert.deepEqual(Object.keys(state),['draft-2'])
  await on.replaced(5,2)
  assert.deepEqual(state,{'draft-5':{text:'b'}})
  await on.replaced(7,6)
  assert.deepEqual(Object.keys(state),['draft-5'])
})
let copies=0
async function popup({tab,lang='ru',state={},current}){
  const ui=new JSDOM(fs.readFileSync(path.join(__dirname,'../extension/popup.html'),'utf8'))
  const calls=[]
  global.document=ui.window.document
  global.window=ui.window
  global.chrome={
    i18n:{getMessage:speak(lang)},
    storage:{session:{
      get:async k=>({[k]:state[k]}),
      set:async obj=>{Object.assign(state,obj)},
      remove:async k=>{delete state[k]}
    }},
    tabs:{query:async()=>[tab]},
    scripting:{executeScript:async({target,func,args})=>{
      calls.push(args[0])
      assert.equal(target.tabId,tab.id)
      assert.ok(!target.allFrames)
      return [{result:current().run(args[0],args[2],args[1])}]
    }}
  }
  await import('../extension/popup.mjs?'+copies++)
  const doc=ui.window.document
  return {doc,calls,state,text:id=>doc.getElementById(id).textContent,
    click:id=>doc.getElementById(id).onclick(),visible:id=>!doc.getElementById(id).hidden}
}
test('popup stores only on request, scopes draft to tab, restores, forgets',async()=>{
  const tab={id:3,url:page}
  let current=fixture()
  const p=await popup({tab,current:()=>current})
  assert.deepEqual(p.calls,[])
  current.box.value='A normal draft'
  await p.click('save')
  assert.equal(p.state['draft-3'].text,current.box.value)
  assert.equal(p.state['draft-3'].page,await fingerprint(page))
  assert.ok(!JSON.stringify(p.state).includes('example.test'))
  assert.ok(p.visible('restore') && !p.visible('save'))
  assert.equal(p.doc.activeElement.id,'restore')
  current=fixture()
  tab.url=page+'?other'
  await p.click('restore')
  assert.equal(current.box.value,'')
  tab.url=page
  await p.click('restore')
  assert.equal(current.box.value,'A normal draft')
  await p.click('forget')
  assert.deepEqual(p.state,{})
  assert.ok(p.visible('save') && !p.visible('restore'))
})
test('popup reports in both languages and leads to the gap',async()=>{
  for(const [lang,word,first] of [['ru','Пропуски','Первое поле: Тема'],['en','Gaps','First field: Тема']]){
    const current=fixture()
    const p=await popup({tab:{id:3,url:page},lang,current:()=>current})
    assert.equal(p.doc.documentElement.lang,lang)
    await p.click('check')
    assert.equal(p.text('word'),word)
    assert.ok(p.text('report').includes(first))
    assert.equal(p.doc.getElementById('report').children.length,4)
    assert.ok(p.visible('focus'))
    current.doc.querySelector('[name=subject]').value='x'
    await p.click('check')
    assert.ok(!p.visible('focus'))
    assert.deepEqual(p.state,{})
  }
})
test('popup is closed on pages it must not touch, but a draft can be deleted there',async()=>{
  for(const tab of [{id:3,url:'http://example.org/'},{id:3,url:'chrome://settings'},{id:3},{id:3,url:page,incognito:true}]){
    const p=await popup({tab,state:{'draft-3':{page:'x',text:'t'}},current:()=>assert.fail()})
    assert.ok(p.doc.getElementById('check').disabled)
    assert.ok(!p.visible('save') && !p.visible('restore'))
    assert.equal(p.text('word'),'Закрыто')
    await p.click('check')
    assert.deepEqual(p.calls,[])
    await p.click('forget')
    assert.deepEqual(p.state,{})
  }
})
test('a page that refuses access leaves a message, not a stuck popup',async()=>{
  const p=await popup({tab:{id:3,url:page},current:()=>{throw Error('denied')}})
  await p.click('check')
  assert.equal(p.text('message'),locale('ru').errorAccess.message)
  assert.ok(!p.doc.getElementById('check').disabled)
})
