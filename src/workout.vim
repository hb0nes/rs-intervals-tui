" Local to this temporary buffer.
if has('syntax')
  setlocal nonumber norelativenumber cursorline nowrap nospell nomodeline
  setlocal nofoldenable
  setlocal scrolloff=4
  syntax clear
  syntax match WorkoutSection /^### workout \d\+$/ display
  syntax match WorkoutField /^date:/
  syntax match WorkoutField /^name:/ nextgroup=WorkoutTitle skipwhite
  syntax match WorkoutTitle /.\+$/ contained
  syntax match WorkoutDate /\d\{4}-\d\d-\d\d/
  syntax match WorkoutCount /\<\d\+x\>/
  syntax match WorkoutTime /\<\d\+\%(\.\d\+\)\?\%(h\|m\|s\|km\|mi\|mtr\)\%(\d\+s\)\?\>/
  syntax match WorkoutTarget /\<\d\+\%(-\d\+\)\?%\|\<\d\+:\d\d\/km\|\<[zZ]\d\>/
  syntax match WorkoutRole /\<intensity=\w\+\|\<Pace\>\|\<Power\>\|\<HR\>/
  highlight WorkoutSection cterm=bold ctermfg=213 guifg=#ef99ff gui=bold
  highlight WorkoutField ctermfg=109 guifg=#87afaf
  highlight WorkoutTitle cterm=bold ctermfg=189 guifg=#d7d7ff gui=bold
  highlight WorkoutDate ctermfg=117 guifg=#87d7ff
  highlight WorkoutTime cterm=bold ctermfg=117 guifg=#87d7ff gui=bold
  highlight WorkoutCount cterm=bold ctermfg=215 guifg=#ffaf5f gui=bold
  highlight WorkoutTarget ctermfg=121 guifg=#87ffaf
  highlight WorkoutRole ctermfg=146 guifg=#afafd7
  if getline(1) =~ '^### workout'
    nnoremap <silent><buffer> ]w :call search('^### workout', 'w')<CR>
    nnoremap <silent><buffer> [w :call search('^### workout', 'bw')<CR>
    setlocal statusline=\ WORKOUTS\ \ \ [w\ ]w\ jump\ \ :wq\ review\ \ :cq\ cancel\ %=%l/%L
  else
    setlocal statusline=\ WORKOUT\ \ :wq\ accept\ \ :cq\ cancel\ %=%l/%L
  endif
  set laststatus=2
  normal! gg
endif
