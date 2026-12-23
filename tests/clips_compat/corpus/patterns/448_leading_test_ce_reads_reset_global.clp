(defglobal ?*level* = 1)
(defrule check (test (= ?*level* 1)) => (printout t "initial level" crlf) (bind ?*level* 5))
