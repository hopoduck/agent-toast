Agent Toast 메이트 캐릭터 폴더 / Desktop mate characters folder
==================================================================

[한국어]

이 폴더에 캐릭터를 넣으면 Agent Toast 설정의 "데스크톱 메이트" 탭에 나타납니다.
캐릭터 하나는 폴더 하나이고, 폴더 이름이 캐릭터 이름이 됩니다.
그 탭의 "프롬프트로 만들기"는 이미지 AI로 2D 캐릭터를 만드는 프롬프트를 줍니다.

1. 2D 캐릭터: 그림이 든 폴더

   내캐릭터\
     idle.webp       평소 모습 (필수)
     working.webp    작업 중
     done.webp       작업 완료
     ask.webp        입력을 기다릴 때
     error.webp      오류
     pet.webp        머리를 쓰다듬을 때
     poke.webp       클릭했을 때
     walk.webp       옆으로 끌 때 (오른쪽으로 걷는 옆모습)

   - idle 그림이 없는 폴더는 캐릭터로 잡히지 않습니다.
   - 그림이 없는 상태는 idle 그림을 대신 씁니다. poke 가 없으면 눌리는 효과만 보입니다.
   - walk 는 오른쪽을 보고 걷는 그림으로 그립니다. 왼쪽으로 끌면 좌우를 뒤집어 씁니다.
     없으면 끄는 동안 몸만 기울어집니다.
   - 형식은 webp, png, gif 입니다. 움직이는 webp 와 gif 는 그대로 재생됩니다.
   - 한 상태에 여러 형식이 있으면 webp, png, gif 순으로 하나를 고릅니다.
   - 갤러리에서 받은 캐릭터 폴더에는 manifest.json 이 들어 있습니다. 받은 캐릭터인지
     알아보는 표식이라, 지우면 갤러리에서 다시 받을 수 있는 상태가 됩니다.

2. 3D 캐릭터: VRM 모델이 든 폴더

   폴더에 모델을 넣고, 상태별 모션을 쓰려면 모션 파일도 같이 넣습니다.

   내모델\
     내모델.vrm      모델 (VRM 0.x, 1.0)
     idle.vrma       평소 모습
     working.vrma    작업 중
     done.vrma       작업 완료
     ask.vrma        입력을 기다릴 때
     error.vrma      오류
     pet.vrma        머리를 쓰다듬을 때
     walk.vrma       옆으로 끌 때 (걷기)

   - 모션 파일은 전부 선택입니다. 모션이 없는 상태에서는 idle 모션으로 서 있고
     표정만 바뀝니다. idle 모션도 없으면 앱에 든 기본 자세로 서 있습니다.
   - walk 모션이 있으면 옆으로 끄는 동안 그쪽으로 몸을 돌려 걷고, 끄는 빠르기에
     맞춰 걸음도 빨라집니다. 없으면 끄는 동안 몸만 기울어집니다.
   - 모션 파일은 VRM Animation(.vrma) 형식이고, 이름은 위 일곱 가지만 읽습니다.
   - 폴더에 .vrm 이 여러 개 있으면 이름순으로 첫 번째를 씁니다.
   - 한 폴더에 .vrm 과 idle 그림이 같이 있으면 3D 캐릭터로 봅니다.
   - 폴더 없이 .vrm 파일만 넣으면 앱이 같은 이름의 폴더를 만들어 그 안으로 옮깁니다.

이 파일은 폴더를 열 때마다 앱이 새로 씁니다. 여기에 적은 내용은 남지 않습니다.


[English]

Characters placed in this folder show up on the "Desktop Mate" tab of the
Agent Toast settings. Each character is a folder, and the folder name becomes
the character's name. "Make one with a prompt" on that tab gives you a prompt that
has an image AI draw a 2D character.

1. 2D character: a folder of images

   MyCharacter\
     idle.webp       resting (required)
     working.webp    an agent is working
     done.webp       task complete
     ask.webp        waiting for your input
     error.webp      error
     pet.webp        while you pet its head
     poke.webp       when clicked
     walk.webp       while dragged sideways (walking to the right, side view)

   - A folder without an idle image is not listed as a character.
   - A state without an image uses the idle image. Without poke, only the
     squash effect plays.
   - Draw walk facing right; it is mirrored while dragged to the left.
     Without it, the character only tilts while dragged.
   - Formats: webp, png, gif. Animated webp and gif play as they are.
   - When a state has several formats, one is picked in the order webp, png, gif.
   - A character folder downloaded from the gallery holds a manifest.json. It
     marks the character as downloaded; delete it and the gallery offers the
     character again.

2. 3D character: a folder holding a VRM model

   Put the model in a folder, and the motion files next to it to use your own
   motions.

   MyModel\
     MyModel.vrm     model (VRM 0.x, 1.0)
     idle.vrma       resting
     working.vrma    an agent is working
     done.vrma       task complete
     ask.vrma        waiting for your input
     error.vrma      error
     pet.vrma        while you pet its head
     walk.vrma       while dragged sideways (walking)

   - Every motion file is optional. A state without one keeps playing the idle
     motion and only the expression changes. Without an idle motion, the model
     stands in the app's built-in resting pose.
   - With a walk motion, the model turns toward where it is dragged and walks,
     faster the faster you drag. Without one, it only tilts while dragged.
   - Motion files are VRM Animation (.vrma), and only the seven names above are read.
   - When a folder holds several .vrm files, the first by name is used.
   - A folder holding both a .vrm and an idle image is a 3D character.
   - A .vrm dropped in without a folder is moved by the app into a new folder
     of the same name.

The app rewrites this file every time the folder is opened. Anything you write
here is lost.
