;; 5 > 10 and 7 > 10 are false, and (w 1) satisfies `1&1`.
(deffacts d (u 5) (v 7) (w 1))
(defrule a (declare (salience 3)) (u ?x&5&:(> ?x 10)) => (printout t "a" crlf))
(defrule b (declare (salience 2)) (v ?x&:(> ?x 10)&7) => (printout t "b" crlf))
(defrule c (declare (salience 1)) (w 1&1) => (printout t "c" crlf))
(defrule z (declare (salience -10)) => (printout t "end" crlf))
