(defrule r
  =>
  (printout t (str-compare abcd abxy 2) " " (str-compare abcd abxy 3) " " (str-compare abxy abcd 3) crlf)
  (printout t (str-compare ab abxy 2) " " (str-compare ab abxy 3) " " (str-compare abxy ab 100) crlf)
  (printout t (str-compare a b 0) " " (str-compare a b -1) " " (str-compare "" "a" 1) crlf)
  (printout t (str-compare [a] "ab" 1) " " (str-compare a b (nth$ 1 (create$ 1.9))) crlf)
  ; The length counts bytes, of which the first of these letters are the same.
  (printout t (str-compare "é" "è" 1) " " (str-compare "é" "è" 2) crlf)
  ; Only the low 32 bits count.
  (printout t (str-compare a b 4294967296) " " (str-compare a b 4294967297) crlf)
  (printout t (funcall str-compare abcd abxy 2) (str-compare (expand$ (create$ abcd abxy 2))) crlf))
