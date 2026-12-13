// Public project identifier. No credentials, analytics or third-party scripts.
export const API_KEY = 'AIzaSyBsNgRnq_E9QUgLdrMzxOsl_5hVf34Mx00';
export const ENDPOINT = `https://identitytoolkit.googleapis.com/v1/accounts:update?key=${API_KEY}`;
const TEXT = {
  en: {page:'Confirm your email · MuIsland',language:'العربية',languageLabel:'Switch to Arabic',eyebrow:'YOUR ACCOUNTS. ONE ISLAND.',headline:['One small step.','Your island awaits.'],lead:'Confirm your email to bring your saved accounts together, wherever you work.',step:'ACCOUNT VERIFICATION',secure:'Secure link',ready:['Make it yours.','You’re one click away from your MuIsland account. Confirm this email, then return to the app to sign in.'],confirm:'Confirm my email',working:['Making it official…','We’re confirming your email. This should only take a moment.'],busy:'Confirming…',success:['You’re all set.','Your email is confirmed. Your MuIsland account is ready — return to the app and sign in with your email and password.'],invalid:['This link isn’t complete.','Open the confirmation link from your latest MuIsland email. If it has expired, choose Sign in in the app to request a new one.'],expired:['A fresh link is needed.','This link has expired or has already been used. If you already confirmed your email, return to MuIsland and sign in. Otherwise, request a new link from the app.'],network:['Let’s try that again.','We couldn’t reach the confirmation service. Check your connection, then try again.'],retry:'Try again',failed:['We couldn’t confirm this email.','Return to MuIsland and request a new confirmation link. Your saved accounts are unchanged.'],nextTitle:'Back to your island',nextCopy:'Open MuIsland → MuIsland account → Sign in.',note:'This confirms your MuIsland email. Your Claude and Codex sign-ins stay private.',bottom:'Made for your everyday workflow.',footer:'Your next account is one click away.',discover:'Discover MuIsland',preview:['A little preview.','This is a design preview. No email address has been confirmed.']},
  ar: {page:'تأكيد بريدك · MuIsland',language:'English',languageLabel:'Switch to English',eyebrow:'حساباتك كلها. في جزيرة واحدة.',headline:['خطوة صغيرة،','وجزيرتك جاهزة.'],lead:'أكّد بريدك لتجمع حساباتك المحفوظة معًا، أينما تعمل.',step:'تأكيد حسابك',secure:'رابط آمن',ready:['خلّيها جزيرتك.','باقي خطوة واحدة لحساب MuIsland. أكّد بريدك، ثم ارجع للتطبيق وسجّل الدخول.'],confirm:'تأكيد بريدي الإلكتروني',working:['بنأكّد بريدك…','جارٍ تأكيد بريدك الإلكتروني. لن يستغرق الأمر سوى لحظات.',],busy:'جارٍ التأكيد…',success:['كله جاهز.','تم تأكيد بريدك الإلكتروني وحساب MuIsland جاهز. ارجع للتطبيق وسجّل الدخول ببريدك وكلمة مرورك.'],invalid:['الرابط مش مكتمل.','افتح رابط التأكيد من أحدث رسالة MuIsland. لو انتهت صلاحيته، اضغط تسجيل الدخول في التطبيق لطلب رابط جديد.'],expired:['محتاجين رابط جديد.','الرابط انتهت صلاحيته أو اتستخدم قبل كده. لو أكّدت بريدك بالفعل، ارجع لـMuIsland وسجّل الدخول. غير كده، اطلب رابطًا جديدًا من التطبيق.'],network:['نجرّب مرة تانية.','تعذّر الاتصال بخدمة التأكيد. اتأكد من اتصال الإنترنت، ثم جرّب مرة تانية.'],retry:'المحاولة مرة أخرى',failed:['تعذّر تأكيد البريد.','ارجع لـMuIsland واطلب رابط تأكيد جديدًا. حساباتك المحفوظة كما هي.',],nextTitle:'ارجع لجزيرتك',nextCopy:'افتح MuIsland ← حساب MuIsland ← تسجيل الدخول.',note:'التأكيد يخص بريد MuIsland فقط. تسجيلات دخول Claude وCodex تفضل خاصة.',bottom:'مصمّم ليوم شغلك.',footer:'حسابك التالي على بُعد نقرة.',discover:'اكتشف MuIsland',preview:['معاينة للتصميم.','دي معاينة للشكل فقط. لم يتم تأكيد أي بريد إلكتروني.']}
};

export function parseAction(href, browserLanguage='en') {
  const url = new URL(href);
  const params = url.searchParams;
  const language = (params.get('lang') || browserLanguage).toLowerCase().startsWith('ar') ? 'ar' : 'en';
  const code = params.get('oobCode') || '';
  const valid = params.getAll('oobCode').length === 1 && params.getAll('mode').length === 1 && code.length >= 16 && code.length <= 2048 && !/[\s\u0000-\u001f\u007f]/u.test(code) && (!params.has('apiKey') || (params.getAll('apiKey').length === 1 && params.get('apiKey') === API_KEY));
  // Firebase applies a custom action URL to every email template. Preserve
  // other existing actions through the fixed, official project handler only.
  let fallback=null;
  if (valid && ['resetPassword','recoverEmail','verifyAndChangeEmail','signIn'].includes(params.get('mode'))) {
    const target=new URL('https://muisland-3ddb8.firebaseapp.com/__/auth/action');
    target.search=new URLSearchParams({mode:params.get('mode'),oobCode:code,apiKey:API_KEY,lang:language});
    fallback=target.href;
  }
  return {language, code:valid && params.get('mode')==='verifyEmail'?code:null, fallback, preview:!params.has('oobCode') && ['ready','success','expired','network'].includes(params.get('preview')) ? params.get('preview') : null};
}

export async function confirmCode(code, fetcher=globalThis.fetch, signal) {
  try {
    const response = await fetcher(ENDPOINT, {method:'POST',mode:'cors',credentials:'omit',referrerPolicy:'no-referrer',headers:{'Content-Type':'application/json'},body:JSON.stringify({oobCode:code}),signal});
    if (!response.ok) {
      let reason='';
      try { const body=await response.json(); reason=body?.error?.message || ''; } catch {}
      if (/INVALID_OOB_CODE|EXPIRED_OOB_CODE/u.test(reason)) return 'expired';
      return response.status>=500 || response.status===429 ? 'network' : 'failed';
    }
    const result=await response.json();
    return result.emailVerified === true ? 'success' : 'failed';
  } catch { return 'network'; }
}

if (typeof document !== 'undefined') {
  const action=parseAction(location.href,navigator.language);
  // Keep the one-time code in memory only, out of subsequent referrers/history.
  history.replaceState(null,'',location.pathname+(action.language==='ar'?'?lang=ar':''));
  let language=action.language, state=action.preview || (action.code?'ready':action.fallback?'other':'invalid'), busy=false;
  const get=id=>document.getElementById(id);
  const symbols={ready:'<rect x="4" y="7" width="24" height="18" rx="4"/><path d="m5 9 11 9L27 9"/>',success:'<path d="m8 16 5 5 11-11"/><circle cx="16" cy="16" r="13"/>',error:'<circle cx="16" cy="16" r="13"/><path d="M16 9v9m0 5h.01"/>'};
  function render() {
    const t=TEXT[language]; document.documentElement.lang=language; document.documentElement.dir=language==='ar'?'rtl':'ltr'; document.title=t.page;
    for (const [id,value] of Object.entries({language:t.language,eyebrow:t.eyebrow,lead:t.lead,step:t.step,secure:t.secure,'next-title':t.nextTitle,'next-copy':t.nextCopy,note:t.note,'bottom-label':t.bottom,'footer-copy':t.footer,'footer-link':t.discover})) get(id).textContent=value;
    get('language').setAttribute('aria-label',t.languageLabel);
    const headline=get('headline'); headline.replaceChildren(document.createTextNode(t.headline[0]),document.createElement('br')); const muted=document.createElement('span'); muted.textContent=t.headline[1]; headline.append(muted);
    const other=language==='ar'?['كمّل إجراء حسابك.','الرابط يخص إجراءً آخر في الحساب. اضغط للمتابعة عبر خدمة حساب MuIsland الآمنة.']:['Continue with your account.','This link is for a different account action. Continue to complete it through MuIsland’s account service.'];
    const copy=state==='other'?other:action.preview && state==='success' ? t.preview : t[state] || t.failed;
    get('title').textContent=copy[0]; get('description').textContent=copy[1];
    const canConfirm=(!!action.code && ['ready','network'].includes(state) || !!action.fallback && state==='other') && !busy;
    get('confirm').hidden=!canConfirm && state!=='working' && !(action.preview && state==='ready'); get('confirm').disabled=!canConfirm;
    get('button-label').textContent=state==='other'?(language==='ar'?'المتابعة بأمان':'Continue securely'):state==='working'?t.busy:state==='network'?t.retry:t.confirm;
    get('next-step').hidden=state!=='success' && state!=='expired';
    const kind=state==='success'?'success':['ready','other'].includes(state)?'ready':state==='working'?'working':'error';
    document.querySelector('.card').dataset.state=kind;
    get('status-icon').innerHTML=`<svg viewBox="0 0 32 32" fill="none">${symbols[kind] || symbols.ready}</svg>`;
  }
  get('language').addEventListener('click',()=>{language=language==='en'?'ar':'en';render();});
  get('confirm').addEventListener('click',async()=>{
    if (state==='other' && action.fallback && !busy) {location.assign(action.fallback);return;}
    if (busy || !action.code || !['ready','network'].includes(state)) return;
    busy=true; state='working'; render();
    const controller=new AbortController(), timeout=setTimeout(()=>controller.abort(),15000);
    try {state=await confirmCode(action.code,globalThis.fetch,controller.signal);} finally {clearTimeout(timeout);busy=false;if(state==='success')action.code=null;render();}
  });
  render();
}
