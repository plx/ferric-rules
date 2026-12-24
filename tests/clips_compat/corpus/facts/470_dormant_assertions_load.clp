; Assertions of globals and conditions that suit their templates, as far as
; loading can tell.
(deftemplate item (slot n (type INTEGER) (range 1 5)) (multislot m))
(deftemplate strict (slot k (default ?NONE)) (slot v))
(deffunction double (?x) (* 2 ?x))
(defglobal
  ?*a* = (if FALSE then (assert (item (n (+ 1 99)) (m 7 abc (create$ x)))) else a)
  ?*b* = (if FALSE then (assert (strict (k 1)) (row 99 (str-cat a))) else b)
  ?*c* = (progn$ (?x (create$ 1 2)) (double ?x))
  ?*d* = (switch ?*c* (case 4 then (funcall double 4)) (default none)))
(deffacts d (x 3 4))
(defrule r1 (declare (salience 3)) (x $?y) (test (if FALSE then (assert (item (n (nth$ 1 ?y)) (m $?y))) else TRUE)) =>
  (printout t "r1 " ?*a* ?*b* ?*c* ?*d* crlf))
(defrule r2 (declare (salience 2)) (x ?y&:(if FALSE then (assert (strict (v 2) (k ?y)))  else TRUE) ?) =>
  (printout t "r2 " ?y crlf))
(defrule r3 (x ? =(if FALSE then (assert (item (n 5) (m)) (row)) else 4)) =>
  (printout t "r3" crlf))
