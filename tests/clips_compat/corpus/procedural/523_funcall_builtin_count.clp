; CLIPS checks the argument count of a system function when it parses a direct
; call. Called by name, many work with fewer or more arguments.
(defrule none (declare (salience 3)) =>
  (printout t "[" (funcall +) "][" (funcall -) "][" (funcall *) "][" (funcall /) "][" (funcall div) "]" crlf)
  (printout t (funcall "=") (funcall <>) (funcall !=) (funcall <) (funcall <=) (funcall >) (funcall >=) crlf)
  (printout t (funcall eq) (funcall neq) (funcall and) (funcall or) (funcall not) (funcall instance-namep) crlf)
  (printout t "[" (funcall str-cat) "][" (funcall sym-cat) "][" (funcall create$) "][" (funcall retract) "][" (funcall close) "]" crlf))
(defrule one (declare (salience 2)) =>
  (printout t (funcall + 3) " " (funcall - 3) " " (funcall * 3) " " (funcall / 3) " " (funcall div 7.9) " " (funcall / 2.5) crlf)
  (printout t (funcall "=" 3) (funcall <> 3) (funcall < 3) (funcall >= 3) (funcall eq a) (funcall neq a) crlf)
  (printout t (funcall and FALSE) (funcall or 3) crlf))
(defrule more (declare (salience 1)) =>
  (printout t (funcall not FALSE x) (funcall instance-namep [a] b) (funcall symbol-to-instance-name a b) (funcall instance-name-to-symbol [a] b) crlf)
  (printout t (funcall first$ (create$ a b) c) (funcall rest$ (create$ a b) c) (funcall subseq$ (create$ a b c) 2 3 4) (funcall delete$ (create$ a b c) 1 1 9) crlf)
  (printout t (funcall next-methodp 1) crlf))
