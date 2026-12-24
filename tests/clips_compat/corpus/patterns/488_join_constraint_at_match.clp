; A constraint that reads a variable of an earlier pattern belongs to the join. It
; sees the global of the moment at which the partial match arrives.
(defglobal ?*limit* = 0)
(deffunction check (?x ?n) (printout t "check " ?x " " ?n crlf) (> ?x ?*limit*))
(defrule joined (go ?n) (b ?x&:(> ?x ?*limit*)&:(check ?x ?n)) => (printout t "joined " ?n crlf))
(deffacts d (b 5) (go 1))
(defrule raise (declare (salience 5)) (initial-fact) => (bind ?*limit* 10) (assert (go 2)))
(defrule z (declare (salience -10)) => (printout t "done" crlf))
