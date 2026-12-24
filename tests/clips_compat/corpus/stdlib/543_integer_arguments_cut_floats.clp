; Where a function takes an INTEGER, a computed FLOAT is cut to one.
(deffunction v (?x) ?x)
(defrule exercise
  =>
  (printout t (oddp (v 3.9)) (evenp (v 3.9)) (oddp (v -3.9)) (evenp (v -0.5)) crlf)
  (printout t (funcall oddp 2.5) " " (oddp (/ 6 2)) crlf)
  (printout t (sub-string (v 1.0) (v 3.0) "abcdef") " " (sub-string (v 2.9) (v 4.9) "abcdef") crlf)
  (printout t "<" (sub-string (v -2.5) (v 0.9) "abcdef") ">" (sub-string (v 0.9) (v 9.5) "abcdef") crlf)
  (printout t (subseq$ (create$ a b c d) (v 1.0) (v 2.0)) (subseq$ (create$ a b c d) (v 2.9) (v 9.5)) crlf)
  (printout t (nth$ (v 2.9) (create$ a b c d)) " " (nth$ (v 0.9) (create$ a b c d)) crlf)
  (printout t (insert$ (create$ a b c d) (v 2.9) x y) (insert$ (create$ a b) (v 9.5) z) crlf)
  (printout t (delete$ (create$ a b c d) (v 2.9) (v 3.1)) (delete$ (create$ a b c d) (v 1.0) (v 1.9)) crlf)
  (printout t (replace$ (create$ a b c d) (v 2.9) (v 3.1) x) crlf)
  (printout t (str-compare abcd abxy (v 2.9)) " " (str-compare abcd abxy (v 3.0)) crlf)
  (loop-for-count (?i (v 1.9) (v 3.9)) do (printout t ?i " "))
  (printout t (format nil "%d %x" (v 12.9) (v -0.5)) crlf))
