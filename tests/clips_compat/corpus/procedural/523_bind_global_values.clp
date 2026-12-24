; bind of a defglobal with several values, one or none.
(defglobal ?*g* = 7 ?*m* = (create$ a b))
(deffunction restore () (bind ?*g*))
(defrule several (declare (salience 3)) =>
  (printout t (bind ?*g* 1 2 3) " " ?*g* crlf)
  (printout t (bind ?*g* (create$ 1 2) 3) (bind ?*g* (create$) (create$)) (bind ?*g* 1 (create$)) crlf)
  (printout t (bind ?*g* (expand$ (create$ 4 5))) (bind ?*g* (expand$ (create$ 8))) crlf))
(defrule none (declare (salience 2)) =>
  (bind ?*g* 9)
  (printout t (bind ?*g*) " " ?*g* crlf)
  (bind ?*g* 9)
  (bind ?*m* x)
  (printout t (restore) ?*g* (bind ?*m*) ?*m* crlf))
(defrule expanded (declare (salience 1)) =>
  (bind ?*g* 9)
  (printout t (bind ?*g* (expand$ (create$))) ?*g* crlf))
