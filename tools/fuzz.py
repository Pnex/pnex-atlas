# Hostile requests on every route of the server: the 5xx, the closed connections, the responses that are not JSON, and
# the requests of more than one second. The exit code is 1 for each of them except the slow requests.
# Usage: python3 tools/fuzz.py <host:port> <seconds> <seed> <set.jsonl>...   (the sets of tools/quality.py)
import sys,json,random,time,http.client,urllib.parse,collections,multiprocessing,concurrent.futures as cf
host=sys.argv[1];end=time.time()+float(sys.argv[2]);seed=int(sys.argv[3])
T=[]
for f in sys.argv[4:]:
    L=open(f,encoding='utf-8').readlines();T+=[json.loads(l)['text'] for l in random.Random(1).sample(L,min(300,len(L)))]
ODD=['\0','\x01','\u200b','\u200f','\ufeff','\u0301'*30,'İ','ß','ﬁ','🏠','👨‍👩‍👧','𠮷','"',"'",'\\','/','//',',',',,,,','(',')','((((','[',']','{','}','*','%','%%','%00','%zz','&','=','#',';','|','--','OR 1=1','AND','NOT','+','-','~','^','^2','?','$','\n','\t','\r\n','１２','½','٣','1/2','0','-1','99999999999999999999','1e999','NaN','a'*140,'a '*70,'1 '*70,'rue '*40,'日'*140,'🏠'*70,'ﷺ'*40,'\u0130'*100,'\ud7ff','\U0010ffff',' '*200]
NUM=['0','-0','90','-90','90.0001','180','-180','181','1e308','1e999','-1e999','NaN','Infinity','','abc','50.8,4.3','50.85','4.35','0x10',' 5','5 ','1e-320','99999999999999999999999','-5','40','41','1.5','٣']
GEO=['focus.point.lat','focus.point.lon','point.lat','point.lon','boundary.circle.lat','boundary.circle.lon','boundary.circle.radius','boundary.rect.min_lat','boundary.rect.max_lat','boundary.rect.min_lon','boundary.rect.max_lon','size','lat','lon','limit','radius','zoom','offset','distance','viewbox','bbox','polygon_geojson','dedupe','debug']
STR={'layers':['address','venue','coarse','street','locality,address',',','foo','',',,,address'],'sources':['osm','oa','wof','openstreetmap','whosonfirst','foo',''],'boundary.country':['BE','BEL','XX','','BE,FR','belgique'],'boundary.gid':['whosonfirst:region:1','x','::',''],'lang':['fr','en','xx','zh-Hant-TW','*','','fr-BE;q=0.1,en'],'categories':['food','','x,y'],'ids':['whosonfirst:locality:101748283','openstreetmap:venue:node/1','a:b:c','::','a',',',',,','openstreetmap:address:way/99999999999999999999'],'format':['json','jsonv2','geojson','geocodejson','xml','x'],'accept-language':['fr','en;q=x'],'countrycodes':['be','be,fr','x'],'osm_ids':['N1,W2,R3','N','X1','','N99999999999999999999'],'osm_tag':['place:city','!x','a:b:c',':'],'layer':['city','house','x'],'type':['housenumber','street','x'],'citycode':['21009','x'],'postcode':['1000','x'],'featureType':['city','x'],'addressdetails':['1','x'],'bounded':['1']}
STRUCT=['address','neighbourhood','borough','locality','county','region','postalcode','country','venue','street','city','state','amenity','housenumber']
ROUTES={'/v1/search':1,'/v1/autocomplete':1,'/v1/search/structured':2,'/v1/reverse':3,'/v1/nearby':3,'/v1/place':4,'/nominatim/search':5,'/nominatim/reverse':3,'/nominatim/lookup':4,'/photon/api':5,'/photon/reverse':3,'/addok/search':5,'/addok/reverse':3}
def text(r):
    t=r.choice(T)
    for _ in range(r.choice([0,1,1,2,4])):
        k=r.random();i=r.randrange(len(t)+1)
        if k<.45:t=t[:i]+r.choice(ODD)+t[i:]
        elif k<.6:t=t[:i]
        elif k<.7:t=t[i:]
        elif k<.8:t=t+' '+r.choice(T)
        elif k<.9:t=t.replace(' ','')
        else:
            w=t.split();r.shuffle(w);t=' '.join(w)
    return t[:r.choice([40,140,400,3000])]
def enc(s,r):
    if r.random()<.03:return urllib.parse.quote_from_bytes(s.encode('utf-8','surrogatepass')[:-1])
    return urllib.parse.quote(s,safe='',errors='surrogatepass')
def req(r):
    p=r.choice(list(ROUTES));k=ROUTES[p];q=[]
    if k==1:q.append(('text',text(r)))
    if k==5:q.append(('q',text(r)))
    if k==2 or k==5 and r.random()<.3:q+=[(a,text(r)) for a in r.sample(STRUCT,r.randint(1,5))]
    if k==3:
        ok=r.random()<.7
        for a in ('point.lat','point.lon') if p[:3]=='/v1' else ('lat','lon'):q.append((a,str((r.uniform(49.5,51.5) if 'lat' in a else r.uniform(2.5,6.4)) if ok else r.choice(NUM))))
    if k==4:q.append(('ids' if p[:3]=='/v1' else 'osm_ids',','.join(r.choice(STR['ids']+STR['osm_ids']) for _ in range(r.choice([1,2,300])))))
    for _ in range(r.choice([0,0,1,2,4])):
        if r.random()<.5:a=r.choice(GEO);q.append((a,r.choice(NUM) if r.random()<.6 else str(r.uniform(-60,60))))
        else:a=r.choice(list(STR));q.append((a,r.choice(STR[a])))
    if r.random()<.05:q.append(q[0] if q else ('text','x'))
    return p+'?'+'&'.join(enc(a,r)+'='+enc(b,r) for a,b in q)
def work(n):
    r=random.Random(seed*1000+n);c=http.client.HTTPConnection(host,timeout=30);out=[];st=collections.Counter();lat=[]
    while time.time()<end:
        u=req(r);t=time.time()
        try:
            c.request('GET',u);x=c.getresponse();b=x.read();s=x.status
            if s!=414 and s!=431 and b'xml' not in b[:60]:
                try: json.loads(b)
                except Exception: s='not JSON %s'%s
        except Exception as e:s=type(e).__name__;c.close();c=http.client.HTTPConnection(host,timeout=30)
        d=time.time()-t;st[s]+=1;lat.append(d)
        if not isinstance(s,int) or s>=500 or d>1:out.append((str(s),round(d,2),u))
    return st,out,lat
st=collections.Counter();O=[];L=[]
with cf.ProcessPoolExecutor(8,mp_context=multiprocessing.get_context("fork")) as ex:
    for a,o,l in ex.map(work,range(8)):st+=a;O+=o;L+=l
L.sort();print(sum(st.values()),dict(st),'p50 %.1f p99 %.1f max %.0f ms'%(L[len(L)//2]*1e3,L[len(L)*99//100]*1e3,L[-1]*1e3))
seen=collections.Counter()
O.sort(key=lambda o:(o[0],-o[1]))
for s,d,u in O:
    k=(s,u.split('?')[0]);seen[k]+=1
    if seen[k]<=3:print(s,d,u[:420])
print(dict(seen))
sys.exit(any(s!='200' and s!='400' for s,_ in seen))
