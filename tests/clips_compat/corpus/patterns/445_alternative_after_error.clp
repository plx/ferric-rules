; An error ends the whole field, so the alternative after it does not count. That
; holds for constants, sums and variables of earlier patterns.
(defrule plain (item ?x&:(> ?x 0)|b) => (printout t "plain" crlf))
(defrule sum (item ?x&:(> (+ ?x 1) 0)|b) => (printout t "sum" crlf))
(defrule joined (k ?k) (item ?x&:(> ?x ?k)|b) => (printout t "joined" crlf))
(defrule untouched (item b) => (printout t "untouched" crlf))
(deffacts d (k 0) (item b))
