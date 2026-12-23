(defrule n1 (not (a)) => (printout t "n1" crlf))
(defrule n2 (not (b)) => (printout t "n2" crlf))
(defrule n3 (not (a)) => (printout t "n3" crlf))
(defrule e1 => (printout t "e1" crlf))
(defrule e2 (test (> 2 1)) => (printout t "e2" crlf))
(defrule e3 => (printout t "e3" crlf))
; The new rules join n3 and e3, which keep the place of the old ones in CLIPS.
(defrule n1 (not (a)) => (printout t "n1" crlf))
(defrule e1 => (printout t "e1" crlf))
