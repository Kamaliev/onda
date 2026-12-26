"""Generate an isolated WDK project from the pinned MIT AudioMirror sample."""
from pathlib import Path
import re
import shutil
import subprocess
import xml.etree.ElementTree as ET

here = Path(__file__).resolve().parent
target = here.parents[1] / 'target'
source = target / 'driver-src/AudioMirror'
project = target / 'wdk/RustCusterAudio'
revision = 'a9618d1ab4114e3e35e8e50ae804a4205315d1f2'
if not (source / '.git').exists():
    subprocess.run(['git', 'init', '-q', str(source)], check=True)
    subprocess.run(['git', 'fetch', '--depth=1', 'https://github.com/JannesP/AudioMirror.git', revision], cwd=source, check=True)
    subprocess.run(['git', 'checkout', '--detach', revision], cwd=source, check=True)
if subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=source).decode().strip() != revision:
    raise RuntimeError('Unexpected AudioMirror revision')
project.mkdir(parents=True, exist_ok=True)
shutil.copyfile(source / 'LICENSE.md', project / 'LICENSE.md')

def replace(text, pattern, replacement, expected=1):
    text, count = re.subn(pattern, replacement, text, flags=re.S)
    if count != expected:
        raise ValueError(f'Unexpected source structure for {pattern}')
    return text

for path in (source / 'AudioMirror').iterdir():
    if path.suffix not in {'.cpp','.h','.inf','.vcxproj'}:
        continue
    name = path.name
    dest = project / name.replace('AudioMirror', 'RustCusterAudio')
    if name == 'RingBuffer.h':
        shutil.copyfile(here / name, dest)
        continue
    if name == 'RingBuffer.cpp':
        dest.write_text('#include "RingBuffer.h"\n')
        continue
    text = path.read_text(encoding='utf-8-sig')
    if name == 'AudioMirror.inf':
        for label in ('Topology', 'Wave'):
            text = text.replace('AudioMirror '+label+' Input','Onda Mic')
            text = text.replace('AudioMirror '+label+' Output','Onda Send')
        text = text.replace('AudioMirror Virtual Device','Onda Audio')
        text = text.replace('AudioMirror','RustCusterAudio').replace('Jannes Peters','Onda')
    if name == 'AudioMirror.vcxproj':
        text = text.replace('AudioMirror','RustCusterAudio')
        text = text.replace('31F31615-77BA-469C-80B9-10AA47185BE8','00E296F2-F1B5-4708-86D5-BC1AFFA90780')
        text = replace(text, '<ItemDefinitionGroup Condition="[^"]+Debug\\|x64[^"]+">', '<ItemDefinitionGroup>')
        # Upstream only specifies portcls and stdunk libraries for Debug x64.
        text = text.replace('<TreatWarningAsError>true','<TreatWarningAsError>false')
        ET.fromstring(text)
    if name.endswith('WaveProperties.h'):
        text = text.replace('44100','48000').replace('176400','192000')
    if name == 'IAdapterCommon.h':
        text = text.replace('#include "Globals.h"', '#include "Globals.h"\n#include "RingBuffer.h"')
        text = text.replace('STDMETHOD_(NTSTATUS, Init)', 'virtual RingBuffer* AudioBus() = 0;\n    STDMETHOD_(NTSTATUS, Init)')
    if name == 'AdapterCommon.h':
        text = text.replace('static LONG m_Instances;', 'RingBuffer bus;\n        static LONG m_Instances;')
        text = text.replace('DECLARE_STD_UNKNOWN()', 'RingBuffer* AudioBus() override { return &bus; }\n        DECLARE_STD_UNKNOWN()')
    if name == 'AdapterCommon.cpp':
        text = replace(text, r'IUnknown\* unknownMic;.*?microphone->SetPairedMiniport\(speaker\);.*?return STATUS_SUCCESS;',
                       'ntStatus = InstallVirtualMic(irp, NULL);\n    if (!NT_SUCCESS(ntStatus)) return ntStatus;\n    return InstallVirtualSpeaker(irp, NULL);')
        text = replace(text, r'm_pDeviceHelper->InstallMinipair', 'ntStatus = m_pDeviceHelper->InstallMinipair', 2)
    if name == 'MiniportWaveRT.h':
        text = replace(text,r'[^\n]*PairedMiniport[^\n]*\n','',2)
    if name == 'MiniportWaveRT.cpp':
        text = replace(text,r'\t\tif \(m_ulSystemAllocated == 1 && m_pPairedMiniport.*?\n\t\t\}', '',2)
        text = replace(text,r'\t\tif \(m_pPairedMiniport && .*?\n\t\t\}', '')
        text = replace(text,r'void MiniportWaveRT::SetPairedMiniport.*?\n\}', '')
        text = replace(text,r'\tif \(m_pPairedMiniport\).*?\n\t\}', '')
        text = text.replace('%n stream with type: %n','%u stream with type: %u')
    if name == 'MiniportWaveRTStream.h':
        text = replace(text,r'[^\n]*(?:PairedStream|WriteAudioPacket)[^\n]*\n','',3)
    if name == 'MiniportWaveRTStream.cpp':
        text = replace(text,r'\tif \(m_RingBuffer\)\n.*?\n\t\}', '')
        text = replace(text,r'\tif \(m_PairedStream\) \{.*?\n\t\}', '')
        text = replace(text,r'm_RingBuffer = new.*?m_RingBuffer->Init\(.*?;', '')
        text = text.replace('m_pMiniport->AddRef();','m_pMiniport->AddRef();\n    m_RingBuffer = m_pMiniport->GetAdapter()->AudioBus();')
        text = replace(text,r'void MiniportWaveRTStream::SetPairedStream.*?NTSTATUS MiniportWaveRTStream::WriteAudioPacket.*?\n\}', '')
        # Discard queued voice on either pin leaving RUN. Enable the bus
        # before starting the timer and ignore redundant RUN notifications.
        text = replace(text, r'm_RingBuffer->Clear\(\);',
                       'm_RingBuffer->SetRunning(m_bCapture != FALSE, true);')
        text = replace(text, r'\tm_KsState = State_;',
                       '\tif (State_ != KSSTATE_RUN) m_RingBuffer->SetRunning(m_bCapture != FALSE, false);\n\tm_KsState = State_;')
        text = replace(text,r'SIZE_T actuallyWritten;.*?\n\t\t\}', 'm_RingBuffer->Take(m_pDmaBuffer + bufferOffset, runWrite);')
        text = replace(text,r'if \(m_PairedStream\) m_PairedStream->WriteAudioPacket.*?;', 'm_RingBuffer->Put(m_pDmaBuffer + bufferOffset, runWrite);')
    dest.write_text(text, encoding='utf-8')
shutil.copyfile(here / 'AudioQueue.hpp', project / 'AudioQueue.hpp')
print(project / 'RustCusterAudio.vcxproj')
